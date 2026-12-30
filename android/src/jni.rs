//! A very small JNI layer: cached method lookups, exceptions turned into values, RAII globals.
//!
//! Calls are written with their full signature, e.g.
//! `call!(env, view, "android/view/View.setVisibility(I)V", 8)`; the method id is resolved once per
//! call site through the *public* declaring class, so vendor subclasses never matter.

use std::cell::{Cell, RefCell};
use std::ffi::{c_void, CString};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::OnceLock;

pub use jni_sys::{jint, jobject as Obj};
use jni_sys::*;

static VM: AtomicPtr<JavaVM> = AtomicPtr::new(null_mut());

#[derive(Clone, Copy)]
pub struct Env(pub *mut JNIEnv);

macro_rules! raw {
    ($env:expr, $f:ident $(, $a:expr)*) => {{
        // SAFETY: every function in the table is present since JNI 1.6, the version we request.
        #[allow(unused_unsafe)]
        unsafe { ((**$env.0).$f.unwrap_unchecked())($env.0 $(, $a)*) }
    }};
}

macro_rules! call {
    ($env:expr, $obj:expr, $spec:literal $(, $a:expr)* $(,)?) => {{
        static M: std::sync::OnceLock<$crate::jni::Method> = std::sync::OnceLock::new();
        let m = M.get_or_init(|| $env.method($spec, false));
        $env.invoke($crate::jni::Arg::arg($obj), m, &[$($crate::jni::Arg::arg($a)),*])
    }};
}

macro_rules! call_static {
    ($env:expr, $spec:literal $(, $a:expr)* $(,)?) => {{
        static M: std::sync::OnceLock<$crate::jni::Method> = std::sync::OnceLock::new();
        let m = M.get_or_init(|| $env.method($spec, true));
        $env.invoke_static(m, &[$($crate::jni::Arg::arg($a)),*])
    }};
}

/// `new!(env, "java/net/URL(Ljava/lang/String;)V", s)`
macro_rules! new {
    ($env:expr, $spec:literal $(, $a:expr)* $(,)?) => {{
        static M: std::sync::OnceLock<$crate::jni::Method> = std::sync::OnceLock::new();
        let m = M.get_or_init(|| $env.constructor($spec));
        $env.construct(m, &[$($crate::jni::Arg::arg($a)),*])
    }};
}

pub struct Method {
    class: jclass,
    id: jmethodID,
    ret: u8,
}
// SAFETY: `class` is a global reference and method ids are valid on every thread.
unsafe impl Send for Method {}
unsafe impl Sync for Method {}

pub trait Arg {
    fn arg(self) -> jvalue;
}
impl Arg for i32 {
    fn arg(self) -> jvalue {
        jvalue { i: self }
    }
}
impl Arg for i64 {
    fn arg(self) -> jvalue {
        jvalue { j: self }
    }
}
impl Arg for f32 {
    fn arg(self) -> jvalue {
        jvalue { f: self }
    }
}
impl Arg for bool {
    fn arg(self) -> jvalue {
        jvalue { z: self as jboolean }
    }
}
impl Arg for Obj {
    fn arg(self) -> jvalue {
        jvalue { l: self }
    }
}
impl Arg for &Global {
    fn arg(self) -> jvalue {
        jvalue { l: self.0 }
    }
}

/// Result of a call. Zero/null if the call threw; see [`Env::error`].
#[derive(Clone, Copy)]
pub struct Val(jvalue);
impl Val {
    pub fn obj(self) -> Obj {
        // SAFETY: the union was zero-initialised, so every field is readable.
        unsafe { self.0.l }
    }
    pub fn int(self) -> i32 {
        unsafe { self.0.i }
    }
    pub fn long(self) -> i64 {
        unsafe { self.0.j }
    }
    pub fn bool(self) -> bool {
        unsafe { self.0.z != 0 }
    }
}

thread_local! {
    static ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
    static ATTACHED: Cell<Option<Attached>> = const { Cell::new(None) };
}

struct Attached;
impl Drop for Attached {
    fn drop(&mut self) {
        let vm = VM.load(Ordering::Relaxed);
        // SAFETY: this thread was attached by `Env::get` and is exiting.
        unsafe { (**vm).DetachCurrentThread.map(|f| f(vm)) };
    }
}

pub fn set_vm(vm: *mut JavaVM) {
    VM.store(vm, Ordering::Relaxed);
}

impl Env {
    /// Environment of the current thread, attaching it to the VM for its lifetime if needed.
    pub fn get() -> Env {
        let vm = VM.load(Ordering::Relaxed);
        let mut env: *mut c_void = null_mut();
        // SAFETY: `vm` was stored by JNI_OnLoad before any other code can run.
        unsafe {
            if (**vm).GetEnv.unwrap()(vm, &mut env, JNI_VERSION_1_6) != JNI_OK {
                let rc = (**vm).AttachCurrentThread.unwrap()(vm, &mut env, null_mut());
                assert_eq!(rc, JNI_OK, "cannot attach thread");
                ATTACHED.set(Some(Attached));
            }
        }
        Env(env.cast())
    }

    pub fn class(self, name: &str) -> jclass {
        let c = CString::new(name).unwrap();
        let local = raw!(self, FindClass, c.as_ptr());
        assert!(!local.is_null(), "class {name} not found");
        let global = raw!(self, NewGlobalRef, local);
        raw!(self, DeleteLocalRef, local);
        global
    }

    fn lookup(self, class: &str, name: &str, sig: &str, is_static: bool) -> Method {
        let class_ref = self.class(class);
        let (n, s) = (CString::new(name).unwrap(), CString::new(sig).unwrap());
        let id = if is_static {
            raw!(self, GetStaticMethodID, class_ref, n.as_ptr(), s.as_ptr())
        } else {
            raw!(self, GetMethodID, class_ref, n.as_ptr(), s.as_ptr())
        };
        assert!(!id.is_null(), "method {class}.{name}{sig} not found");
        let ret = sig.as_bytes()[sig.find(')').unwrap() + 1];
        Method { class: class_ref, id, ret }
    }

    pub fn method(self, spec: &str, is_static: bool) -> Method {
        let (path, _) = spec.split_once('(').unwrap();
        let (class, name) = path.rsplit_once('.').unwrap();
        self.lookup(class, name, &spec[path.len()..], is_static)
    }

    pub fn constructor(self, spec: &str) -> Method {
        let (class, _) = spec.split_once('(').unwrap();
        self.lookup(class, "<init>", &spec[class.len()..], false)
    }

    pub fn invoke(self, obj: jvalue, m: &Method, args: &[jvalue]) -> Val {
        let (o, id, a) = (unsafe { obj.l }, m.id, args.as_ptr());
        let mut v = jvalue { j: 0 };
        if o.is_null() {
            ERROR.set(Some("null receiver".into()));
            return Val(v);
        }
        match m.ret {
            b'V' => raw!(self, CallVoidMethodA, o, id, a),
            b'Z' => v.z = raw!(self, CallBooleanMethodA, o, id, a),
            b'I' => v.i = raw!(self, CallIntMethodA, o, id, a),
            b'J' => v.j = raw!(self, CallLongMethodA, o, id, a),
            b'F' => v.f = raw!(self, CallFloatMethodA, o, id, a),
            _ => v.l = raw!(self, CallObjectMethodA, o, id, a),
        }
        self.checked(v)
    }

    pub fn invoke_static(self, m: &Method, args: &[jvalue]) -> Val {
        let (c, id, a) = (m.class, m.id, args.as_ptr());
        let mut v = jvalue { j: 0 };
        match m.ret {
            b'V' => raw!(self, CallStaticVoidMethodA, c, id, a),
            b'Z' => v.z = raw!(self, CallStaticBooleanMethodA, c, id, a),
            b'I' => v.i = raw!(self, CallStaticIntMethodA, c, id, a),
            b'J' => v.j = raw!(self, CallStaticLongMethodA, c, id, a),
            b'F' => v.f = raw!(self, CallStaticFloatMethodA, c, id, a),
            _ => v.l = raw!(self, CallStaticObjectMethodA, c, id, a),
        }
        self.checked(v)
    }

    pub fn construct(self, m: &Method, args: &[jvalue]) -> Obj {
        let l = raw!(self, NewObjectA, m.class, m.id, args.as_ptr());
        self.checked(jvalue { l }).obj()
    }

    /// `super.name(args)` for a void method, called from an overriding native method.
    pub fn call_super(self, obj: Obj, class: &str, name: &str, sig: &str, args: &[jvalue]) {
        let m = self.lookup(class, name, sig, false);
        raw!(self, CallNonvirtualVoidMethodA, obj, m.class, m.id, args.as_ptr());
        raw!(self, DeleteGlobalRef, m.class);
        self.checked(jvalue { j: 0 });
    }

    fn checked(self, v: jvalue) -> Val {
        if raw!(self, ExceptionCheck) == 0 {
            return Val(v);
        }
        let ex = raw!(self, ExceptionOccurred);
        raw!(self, ExceptionClear);
        let text = self.string(call!(self, ex, "java/lang/Throwable.toString()Ljava/lang/String;").obj());
        raw!(self, DeleteLocalRef, ex);
        log(&text);
        ERROR.set(Some(text));
        Val(jvalue { j: 0 })
    }

    /// Take the message of the last exception thrown on this thread.
    pub fn error(self) -> Option<String> {
        ERROR.take()
    }

    /// Run `f` with its own local-reference frame; required on long-lived native threads.
    pub fn frame<T>(self, f: impl FnOnce() -> T) -> T {
        raw!(self, PushLocalFrame, 32);
        let out = f();
        raw!(self, PopLocalFrame, null_mut());
        out
    }

    pub fn str(self, s: &str) -> Obj {
        let u: Vec<u16> = s.encode_utf16().collect();
        raw!(self, NewString, u.as_ptr(), u.len() as jsize)
    }

    pub fn string(self, s: Obj) -> String {
        if s.is_null() {
            return String::new();
        }
        let len = raw!(self, GetStringLength, s);
        let mut buf = vec![0u16; len as usize];
        raw!(self, GetStringRegion, s, 0, len, buf.as_mut_ptr());
        String::from_utf16_lossy(&buf)
    }

    pub fn bytes(self, data: &[u8]) -> Obj {
        let arr = raw!(self, NewByteArray, data.len() as jsize);
        self.write_bytes(arr, 0, data);
        arr
    }

    pub fn write_bytes(self, arr: Obj, at: i32, data: &[u8]) {
        raw!(self, SetByteArrayRegion, arr, at, data.len() as jsize, data.as_ptr().cast());
        self.checked(jvalue { j: 0 });
    }

    pub fn read_bytes(self, arr: Obj, out: &mut [u8]) {
        raw!(self, GetByteArrayRegion, arr, 0, out.len() as jsize, out.as_mut_ptr().cast());
    }

    pub fn ints(self, data: &[i32]) -> Obj {
        let arr = raw!(self, NewIntArray, data.len() as jsize);
        raw!(self, SetIntArrayRegion, arr, 0, data.len() as jsize, data.as_ptr());
        arr
    }

    pub fn object_array(self, class: &str, items: &[Obj]) -> Obj {
        let c = CString::new(class).unwrap();
        let class = raw!(self, FindClass, c.as_ptr());
        let arr = raw!(self, NewObjectArray, items.len() as jsize, class, null_mut());
        for (i, o) in items.iter().enumerate() {
            raw!(self, SetObjectArrayElement, arr, i as jsize, *o);
        }
        arr
    }

    pub fn global(self, obj: Obj) -> Global {
        Global(raw!(self, NewGlobalRef, obj))
    }
}

/// Owned global reference.
pub struct Global(Obj);
// SAFETY: JNI global references may be used from any thread.
unsafe impl Send for Global {}
unsafe impl Sync for Global {}
impl Global {
    pub fn obj(&self) -> Obj {
        self.0
    }
}
impl Drop for Global {
    fn drop(&mut self) {
        let env = Env::get();
        raw!(env, DeleteGlobalRef, self.0);
    }
}

struct OwnClass {
    ctor: Method,
    id_field: Option<usize>,
}
static OWN: OnceLock<Vec<(&'static str, OwnClass)>> = OnceLock::new();

/// Bind every method in the class table to its Rust implementation.
pub fn register(env: Env, native: impl Fn(&str, &str) -> *mut c_void) {
    let own = crate::classes::CLASSES.iter().map(|c| {
        let ctor = env.constructor(&format!("{}/{}()V", crate::classes::PACKAGE, c.name));
        let names: Vec<(CString, CString)> = c
            .methods
            .iter()
            .map(|(n, s)| (CString::new(*n).unwrap(), CString::new(*s).unwrap()))
            .collect();
        let table: Vec<JNINativeMethod> = names
            .iter()
            .zip(c.methods)
            .map(|((n, s), m)| JNINativeMethod {
                name: n.as_ptr().cast_mut(),
                signature: s.as_ptr().cast_mut(),
                fnPtr: native(c.name, m.0),
            })
            .collect();
        let rc = raw!(env, RegisterNatives, ctor.class, table.as_ptr(), table.len() as jint);
        assert_eq!(rc, JNI_OK, "RegisterNatives {}", c.name);
        let id_field = c
            .has_id
            .then(|| raw!(env, GetFieldID, ctor.class, c"i".as_ptr(), c"I".as_ptr()) as usize);
        (c.name, OwnClass { ctor, id_field })
    });
    let _ = OWN.set(own.collect());
}

fn own(name: &str) -> &'static OwnClass {
    &OWN.get().unwrap().iter().find(|c| c.0 == name).unwrap().1
}

impl Env {
    /// Instantiate one of our own classes, tagging it with `id`.
    pub fn own(self, name: &str, id: i32) -> Obj {
        let c = own(name);
        let obj = self.construct(&c.ctor, &[]);
        if let Some(f) = c.id_field {
            raw!(self, SetIntField, obj, f as jfieldID, id);
        }
        obj
    }

    pub fn own_id(self, class: &str, obj: Obj) -> i32 {
        raw!(self, GetIntField, obj, own(class).id_field.unwrap() as jfieldID)
    }

    pub fn own_class(self, name: &str) -> Obj {
        own(name).ctor.class
    }
}

pub fn log(msg: &str) {
    #[link(name = "log")]
    extern "C" {
        fn __android_log_write(prio: i32, tag: *const i8, text: *const i8) -> i32;
    }
    if let Ok(text) = CString::new(msg.replace('\0', "")) {
        // SAFETY: both strings are NUL-terminated and outlive the call.
        unsafe { __android_log_write(4, c"mintube".as_ptr().cast(), text.as_ptr().cast()) };
    }
}
