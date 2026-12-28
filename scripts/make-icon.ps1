# Draws resources/icon-source.png (1024x1024) with System.Drawing.
Add-Type -AssemblyName System.Drawing
$size = 1024
$bmp = [System.Drawing.Bitmap]::new($size, $size)
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
$g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
$g.Clear([System.Drawing.Color]::Transparent)

function New-RoundedPath([single]$x, [single]$y, [single]$w, [single]$h, [single]$r) {
    $p = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $d = $r * 2
    $p.AddArc($x, $y, $d, $d, 180, 90)
    $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $p.CloseFigure()
    return $p
}
function C([int]$r, [int]$g, [int]$b) { return [System.Drawing.Color]::FromArgb(255, $r, $g, $b) }
function P([single]$x, [single]$y) { return [System.Drawing.PointF]::new($x, $y) }

# Background rounded square, deep ink blue -> violet gradient
$bgPath = New-RoundedPath 64 64 896 896 196
$bgBrush = [System.Drawing.Drawing2D.LinearGradientBrush]::new((P 64 64), (P 960 960), (C 34 44 84), (C 88 66 196))
$g.FillPath($bgBrush, $bgPath)

# Spectrum ring
$cx = 512; $cy = 470; $rOuter = 250; $rInner = 148
$colors = @((C 255 92 92), (C 255 178 72), (C 255 232 86), (C 112 224 128), (C 84 196 255), (C 132 120 255), (C 236 110 220))
$sweep = 300.0; $start = -60.0; $seg = $sweep / ($colors.Count - 1)
for ($i = 0; $i -lt $colors.Count - 1; $i++) {
    $br = [System.Drawing.Drawing2D.LinearGradientBrush]::new((P ($cx - $rOuter) ($cy - $rOuter)), (P ($cx + $rOuter) ($cy + $rOuter)), $colors[$i], $colors[$i + 1])
    $g.FillPie($br, $cx - $rOuter, $cy - $rOuter, $rOuter * 2, $rOuter * 2, [single]($start + $i * $seg), [single]($seg + 1.0))
}
$hole = [System.Drawing.SolidBrush]::new((C 52 52 132))
$g.FillEllipse($hole, $cx - $rInner, $cy - $rInner, $rInner * 2, $rInner * 2)

# Pipette
$state = $g.Save()
$g.TranslateTransform(512, 520)
$g.RotateTransform(38)
$tubePath = New-RoundedPath -62 -330 124 400 34
$tubeBrush = [System.Drawing.Drawing2D.LinearGradientBrush]::new((P -62 -330), (P 62 70), (C 250 252 255), (C 206 214 240))
$g.FillPath($tubeBrush, $tubePath)
$liqPath = New-RoundedPath -40 -20 80 78 22
$liqBrush = [System.Drawing.Drawing2D.LinearGradientBrush]::new((P -40 -20), (P 40 58), (C 255 120 150), (C 255 196 92))
$g.FillPath($liqBrush, $liqPath)
$collar = New-RoundedPath -92 -400 184 110 30
$collarBrush = [System.Drawing.Drawing2D.LinearGradientBrush]::new((P -92 -400), (P 92 -290), (C 60 72 130), (C 30 36 78))
$g.FillPath($collarBrush, $collar)
$bulb = New-RoundedPath -76 -520 152 130 26
$bulbBrush = [System.Drawing.Drawing2D.LinearGradientBrush]::new((P -76 -520), (P 76 -390), (C 96 112 190), (C 44 54 110))
$g.FillPath($bulbBrush, $bulb)
$tip = [System.Drawing.PointF[]]@((P -34 66), (P 34 66), (P 8 226), (P -8 226))
$tipBrush = [System.Drawing.SolidBrush]::new((C 232 238 255))
$g.FillPolygon($tipBrush, $tip)
$hlBrush = [System.Drawing.SolidBrush]::new([System.Drawing.Color]::FromArgb(150, 255, 255, 255))
$g.FillRectangle($hlBrush, -44, -280, 14, 260)
$dropBrush = [System.Drawing.SolidBrush]::new((C 255 210 96))
$drop = [System.Drawing.Drawing2D.GraphicsPath]::new()
$drop.AddBezier(-16, 250, 30, 296, 30, 322, 0, 322)
$drop.AddBezier(0, 322, -30, 322, -30, 296, -16, 250)
$drop.CloseFigure()
$g.FillPath($dropBrush, $drop)
$g.Restore($state)

$out = Join-Path $PSScriptRoot '..\resources\icon-source.png'
$bmp.Save($out, [System.Drawing.Imaging.ImageFormat]::Png)
$g.Dispose(); $bmp.Dispose()
Get-Item $out | Select-Object Name, Length