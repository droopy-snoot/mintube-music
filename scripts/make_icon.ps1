param(
    [string]$OutPath = (Join-Path (Split-Path -Parent $PSScriptRoot) "assets\mintube.ico")
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

$dir = Split-Path -Parent $OutPath
if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }

function New-RoundedRectPath([float]$x, [float]$y, [float]$w, [float]$h, [float]$r) {
    $d = $r * 2.0
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $path.AddArc($x, $y, $d, $d, 180, 90)
    $path.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $path.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $path.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $path.CloseFigure()
    return $path
}

$sizes = @(16, 24, 32, 48, 64, 128, 256)
$pngBuffers = New-Object System.Collections.Generic.List[byte[]]

foreach ($sz in $sizes) {
    $bmp = New-Object System.Drawing.Bitmap($sz, $sz, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.Clear([System.Drawing.Color]::Transparent)

    # Original MinTube Music mark: dark rounded tile + 3 mint equalizer bars
    $pad = [float]($sz * 0.06)
    $tile = [float]($sz - 2 * $pad)
    $corner = [float]($tile * 0.24)
    $tilePath = New-RoundedRectPath $pad $pad $tile $tile $corner

    $bgBrush = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
        (New-Object System.Drawing.PointF($pad, $pad)),
        (New-Object System.Drawing.PointF(($pad + $tile), ($pad + $tile))),
        [System.Drawing.Color]::FromArgb(255, 29, 34, 37),
        [System.Drawing.Color]::FromArgb(255, 18, 20, 23)
    )
    $g.FillPath($bgBrush, $tilePath)

    $borderPenW = [Math]::Max(1.0, [float]($sz * 0.025))
    $borderPen = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(140, 45, 212, 191), $borderPenW)
    $g.DrawPath($borderPen, $tilePath)

    # Three centered mint/teal rounded vertical bars (42%, 82%, 58% of inner height)
    $barW = [Math]::Max(2.0, [float]($sz * 0.13))
    $gap = [Math]::Max(1.5, [float]($sz * 0.09))
    $totalW = ($barW * 3) + ($gap * 2)
    $startX = [float](($sz - $totalW) / 2.0)
    $maxBarH = [float]($tile * 0.62)
    $cy = [float]($sz / 2.0)
    $heights = @(0.46, 0.94, 0.64)
    $colorsTop = @(
        [System.Drawing.Color]::FromArgb(255, 45, 212, 191),  # #2DD4BF teal-mint
        [System.Drawing.Color]::FromArgb(255, 52, 211, 153),  # #34D399 emerald-mint
        [System.Drawing.Color]::FromArgb(255, 110, 231, 183)  # #6EE7B7 light mint
    )
    $colorsBot = @(
        [System.Drawing.Color]::FromArgb(255, 20, 184, 166),  # #14B8A6
        [System.Drawing.Color]::FromArgb(255, 16, 185, 129),  # #10B981
        [System.Drawing.Color]::FromArgb(255, 45, 212, 191)   # #2DD4BF
    )

    for ($i = 0; $i -lt 3; $i++) {
        $bh = [Math]::Max($barW, [float]($maxBarH * $heights[$i]))
        $bx = [float]($startX + $i * ($barW + $gap))
        $by = [float]($cy - $bh / 2.0)
        $br = [float]($barW / 2.0)
        $bp = New-RoundedRectPath $bx $by $barW $bh $br
        $bb = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
            (New-Object System.Drawing.PointF($bx, $by)),
            (New-Object System.Drawing.PointF($bx, ($by + $bh))),
            $colorsTop[$i],
            $colorsBot[$i]
        )
        $g.FillPath($bb, $bp)
        $bb.Dispose()
        $bp.Dispose()
    }

    $borderPen.Dispose()
    $bgBrush.Dispose()
    $tilePath.Dispose()
    $g.Dispose()

    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    $pngBuffers.Add($ms.ToArray())
    $ms.Dispose()
}

$fs = [System.IO.File]::Create($OutPath)
$bw = New-Object System.IO.BinaryWriter($fs)
$bw.Write([uint16]0)
$bw.Write([uint16]1)
$bw.Write([uint16]$sizes.Count)

$offset = 6 + (16 * $sizes.Count)
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $sz = $sizes[$i]
    $data = $pngBuffers[$i]
    $dim = if ($sz -ge 256) { [byte]0 } else { [byte]$sz }
    $bw.Write($dim)
    $bw.Write($dim)
    $bw.Write([byte]0)
    $bw.Write([byte]0)
    $bw.Write([uint16]1)
    $bw.Write([uint16]32)
    $bw.Write([uint32]$data.Length)
    $bw.Write([uint32]$offset)
    $offset += $data.Length
}
foreach ($data in $pngBuffers) { $bw.Write($data) }
$bw.Flush()
$bw.Dispose()
$fs.Dispose()
Write-Output "Generated $OutPath ($((Get-Item -LiteralPath $OutPath).Length) bytes)"
