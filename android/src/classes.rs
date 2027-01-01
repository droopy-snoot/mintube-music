//! Single source of truth for the handful of classes Android insists must exist in a `.dex`.
//!
//! The APK builder (`android/apk`) turns this table into `classes.dex`; the native library uses the
//! same table to bind every method to a Rust function. No Java or Kotlin is involved: the only
//! bytecode ever emitted is a constructor calling `super()` and a static `System.loadLibrary`.

pub struct Class {
    /// Name inside the application package.
    pub name: &'static str,
    pub extends: &'static str,
    pub implements: &'static [&'static str],
    /// Emit `static { System.loadLibrary("mintube") }` (classes the system can instantiate first).
    pub loads_library: bool,
    /// Emit a `public int i` field, used by Rust to tell instances apart.
    pub has_id: bool,
    /// `native` methods as (name, JNI signature).
    pub methods: &'static [(&'static str, &'static str)],
}

pub const PACKAGE: &str = "io/github/droopy_snoot/mintube";

pub const CLASSES: &[Class] = &[
    Class {
        name: "App",
        extends: "android/app/Activity",
        implements: &[],
        loads_library: true,
        has_id: false,
        methods: &[
            ("onCreate", "(Landroid/os/Bundle;)V"),
            ("onStart", "()V"),
            ("onStop", "()V"),
            ("onDestroy", "()V"),
            ("onBackPressed", "()V"),
        ],
    },
    Class {
        name: "Svc",
        extends: "android/app/Service",
        implements: &[],
        loads_library: true,
        has_id: false,
        methods: &[
            ("onBind", "(Landroid/content/Intent;)Landroid/os/IBinder;"),
            ("onStartCommand", "(Landroid/content/Intent;II)I"),
            ("onTaskRemoved", "(Landroid/content/Intent;)V"),
            ("onDestroy", "()V"),
        ],
    },
    Class {
        name: "On",
        extends: "java/lang/Object",
        implements: &[
            "java/lang/Runnable",
            "android/view/View$OnClickListener",
            "android/widget/AdapterView$OnItemClickListener",
            "android/widget/AdapterView$OnItemLongClickListener",
            "android/widget/TextView$OnEditorActionListener",
            "android/widget/PopupMenu$OnMenuItemClickListener",
            "android/text/TextWatcher",
            "android/view/View$OnTouchListener",
            "android/widget/SeekBar$OnSeekBarChangeListener",
            "android/media/MediaPlayer$OnPreparedListener",
            "android/media/MediaPlayer$OnCompletionListener",
            "android/media/MediaPlayer$OnErrorListener",
            "android/media/AudioManager$OnAudioFocusChangeListener",
            "android/app/AlarmManager$OnAlarmListener",
        ],
        loads_library: false,
        has_id: true,
        methods: &[
            ("run", "()V"),
            ("onClick", "(Landroid/view/View;)V"),
            ("onTouch", "(Landroid/view/View;Landroid/view/MotionEvent;)Z"),
            ("onItemClick", "(Landroid/widget/AdapterView;Landroid/view/View;IJ)V"),
            ("onItemLongClick", "(Landroid/widget/AdapterView;Landroid/view/View;IJ)Z"),
            ("onEditorAction", "(Landroid/widget/TextView;ILandroid/view/KeyEvent;)Z"),
            ("onMenuItemClick", "(Landroid/view/MenuItem;)Z"),
            ("beforeTextChanged", "(Ljava/lang/CharSequence;III)V"),
            ("onTextChanged", "(Ljava/lang/CharSequence;III)V"),
            ("afterTextChanged", "(Landroid/text/Editable;)V"),
            ("onProgressChanged", "(Landroid/widget/SeekBar;IZ)V"),
            ("onStartTrackingTouch", "(Landroid/widget/SeekBar;)V"),
            ("onStopTrackingTouch", "(Landroid/widget/SeekBar;)V"),
            ("onPrepared", "(Landroid/media/MediaPlayer;)V"),
            ("onCompletion", "(Landroid/media/MediaPlayer;)V"),
            ("onError", "(Landroid/media/MediaPlayer;II)Z"),
            ("onAudioFocusChange", "(I)V"),
            ("onAlarm", "()V"),
        ],
    },
    Class {
        name: "Rows",
        extends: "android/widget/BaseAdapter",
        implements: &[],
        loads_library: false,
        has_id: true,
        methods: &[
            ("getCount", "()I"),
            ("getItem", "(I)Ljava/lang/Object;"),
            ("getItemId", "(I)J"),
            ("getView", "(ILandroid/view/View;Landroid/view/ViewGroup;)Landroid/view/View;"),
        ],
    },
    Class {
        name: "Source",
        extends: "android/media/MediaDataSource",
        implements: &[],
        loads_library: false,
        has_id: true,
        methods: &[("readAt", "(J[BII)I"), ("getSize", "()J"), ("close", "()V")],
    },
    Class {
        name: "Remote",
        extends: "android/media/session/MediaSession$Callback",
        implements: &[],
        loads_library: false,
        has_id: false,
        methods: &[
            ("onPlay", "()V"),
            ("onPause", "()V"),
            ("onStop", "()V"),
            ("onSkipToNext", "()V"),
            ("onSkipToPrevious", "()V"),
            ("onSeekTo", "(J)V"),
            ("onCustomAction", "(Ljava/lang/String;Landroid/os/Bundle;)V"),
        ],
    },
    Class {
        name: "Noisy",
        extends: "android/content/BroadcastReceiver",
        implements: &[],
        loads_library: false,
        has_id: false,
        methods: &[("onReceive", "(Landroid/content/Context;Landroid/content/Intent;)V")],
    },
    Class {
        name: "Web",
        extends: "android/webkit/WebViewClient",
        implements: &[],
        loads_library: false,
        has_id: false,
        methods: &[("onPageFinished", "(Landroid/webkit/WebView;Ljava/lang/String;)V")],
    },
];
