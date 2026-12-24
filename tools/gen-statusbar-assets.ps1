param(
    [string]$OutDir = (Join-Path (Split-Path -Parent $PSScriptRoot) "xunyin-tsf\src\assets")
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

# 状态栏资源生成（2 倍预渲染，运行时按 DPI 缩放）
# 形制：悬浮胶囊，条厚 32dp、拖动柄 14dp、每格 32dp（共 5 格）。
# 背景：柔和竖向渐变 + 1px 浅色描边 + 顶部内高光，圆角为完整半圆。
# 激活/悬停：格内圆角胶囊（内缩 2dp）；激活态为蓝青渐变 + 内高光边。
# 图标与文字均为白色 alpha 蒙版，运行时按状态 tint。

$S = 2
$CELL = 32
$GRIP = 14
$H = 32
$W = $GRIP + $CELL * 5          # 174：拖动柄 + 中/英 + 标点 + 全半角 + 符号 + 设置
$AW = $W * $S                    # 348
$AH = $H * $S                    # 64
$Tile = $CELL * $S               # 64（单格 tile 尺寸）

$out = $OutDir
New-Item -ItemType Directory -Force -Path $out | Out-Null

# 颜色（ARGB）
$BG_TOP   = [System.Drawing.Color]::FromArgb(250, 253, 254, 255)
$BG_BOT   = [System.Drawing.Color]::FromArgb(250, 242, 246, 252)
$BORDER   = [System.Drawing.Color]::FromArgb(255, 209, 219, 232)
$INNER_HI = [System.Drawing.Color]::FromArgb(165, 255, 255, 255)
$INNER_SH = [System.Drawing.Color]::FromArgb(52, 96, 122, 160)
$GRIPC    = [System.Drawing.Color]::FromArgb(255, 166, 179, 197)
$ACT_A    = [System.Drawing.Color]::FromArgb(255, 92, 157, 249)
$ACT_B    = [System.Drawing.Color]::FromArgb(255, 42, 109, 224)
$ACT_HI   = [System.Drawing.Color]::FromArgb(120, 255, 255, 255)
$HOVER_BG = [System.Drawing.Color]::FromArgb(255, 233, 242, 254)
$HOVER_BD = [System.Drawing.Color]::FromArgb(255, 205, 223, 250)

function New-Bmp([int]$bw, [int]$bh) {
    $b = New-Object System.Drawing.Bitmap($bw, $bh, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($b)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
    $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit
    return @{ Bmp = $b; G = $g }
}

function Save-Bgra($ctx, [string]$name) {
    $b = $ctx.Bmp
    $bw = $b.Width; $bh = $b.Height
    $rect = New-Object System.Drawing.Rectangle(0, 0, $bw, $bh)
    $data = $b.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $bytes = New-Object byte[] ($data.Stride * $bh)
    [System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $bytes, 0, $bytes.Length)
    $b.UnlockBits($data)
    $fs = [System.IO.File]::Create((Join-Path $out "$name.bin"))
    $w = New-Object System.IO.BinaryWriter($fs)
    $w.Write([uint32]$bw); $w.Write([uint32]$bh)
    $w.Write($bytes)
    $w.Close()
    $ctx.G.Dispose(); $b.Dispose()
}

function RoundRect([float]$x, [float]$y, [float]$w, [float]$h, [float]$r) {
    $p = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = 2 * $r
    if ($d -gt $w) { $d = $w }
    if ($d -gt $h) { $d = $h }
    $p.AddArc($x, $y, $d, $d, 180, 90)
    $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $p.CloseFigure()
    return $p
}

function New-GradientBrush([System.Drawing.RectangleF]$r, [System.Drawing.Color]$c1, [System.Drawing.Color]$c2, [float]$angle) {
    $b = New-Object System.Drawing.Drawing2D.LinearGradientBrush($r, $c1, $c2, $angle)
    return $b
}

# ── 整条背景：柔和渐变胶囊 + 描边 + 顶部内高光 + 左侧拖动柄点阵 ─────────────
function Make-BarBg() {
    $ctx = New-Bmp $AW $AH
    $g = $ctx.G
    $radius = ($AH - 1) / 2.0
    $body = RoundRect 0.5 0.5 ($AW - 1) ($AH - 1) $radius
    $rect = New-Object System.Drawing.RectangleF(0, 0, $AW, $AH)
    $grad = New-GradientBrush $rect $BG_TOP $BG_BOT 90
    $g.FillPath($grad, $body)
    $grad.Dispose()
    # 1px 外描边
    $pen = New-Object System.Drawing.Pen($BORDER, 1.2)
    $g.DrawPath($pen, $body)
    $pen.Dispose()
    # 顶部内高光（只露上半段，营造玻璃质感）
    $hiPath = RoundRect 2.0 1.5 ($AW - 4.0) ($AH - 3.0) ($radius - 1.5)
    $hiPen = New-Object System.Drawing.Pen($INNER_HI, 1.2)
    $g.DrawPath($hiPen, $hiPath)
    $hiPen.Dispose(); $hiPath.Dispose()
    # 底部极淡内阴影
    $shPath = RoundRect 3.0 3.0 ($AW - 6.0) ($AH - 5.0) ($radius - 2.0)
    $shPen = New-Object System.Drawing.Pen($INNER_SH, 1.0)
    $g.DrawPath($shPen, $shPath)
    $shPen.Dispose(); $shPath.Dispose()
    $body.Dispose()
    # 拖动柄：2 列 × 3 行小圆点，居中于柄区
    $dot = 1.9 * $S
    $gap = 3.3 * $S
    $cx = ($GRIP * $S) / 2.0
    $cy = $AH / 2.0
    $brush = New-Object System.Drawing.SolidBrush($GRIPC)
    for ($row = 0; $row -lt 3; $row++) {
        for ($col = 0; $col -lt 2; $col++) {
            $x = $cx + ($col - 0.5) * $gap - $dot / 2
            $y = $cy + ($row - 1) * $gap - $dot / 2
            $g.FillEllipse($brush, [float]$x, [float]$y, [float]$dot, [float]$dot)
        }
    }
    $brush.Dispose()
    Save-Bgra $ctx "bar_bg"
}

# ── 单格高亮 tile：圆角胶囊，内缩 2dp（2x 下 4px）────────────────────────────
function Make-CellTile([string]$name, [System.Drawing.Color]$color) {
    $ctx = New-Bmp $Tile $Tile
    $g = $ctx.G
    $inset = 2.0 * $S
    $x = $inset / 2.0
    $y = [float]$inset
    $w = $Tile - $inset
    $hh = $Tile - $inset * 2
    $r = [Math]::Min($w, $hh) * 0.34
    $p = RoundRect $x $y $w $hh $r
    $g.FillPath((New-Object System.Drawing.SolidBrush($color)), $p)
    $p.Dispose()
    Save-Bgra $ctx $name
}

function Make-ActiveTile() {
    $ctx = New-Bmp $Tile $Tile
    $g = $ctx.G
    $inset = 2.0 * $S
    $x = $inset / 2.0
    $y = [float]$inset
    $w = $Tile - $inset
    $hh = $Tile - $inset * 2
    $r = [Math]::Min($w, $hh) * 0.34
    $p = RoundRect $x $y $w $hh $r
    $rect = New-Object System.Drawing.RectangleF($x, $y, $w, $hh)
    $grad = New-GradientBrush $rect $ACT_A $ACT_B 55
    $g.FillPath($grad, $p)
    $grad.Dispose()
    # 内高光边
    $inner = RoundRect ($x + 1.6) ($y + 1.6) ($w - 3.2) ($hh - 3.2) ($r - 1.6)
    $pen = New-Object System.Drawing.Pen($ACT_HI, 1.2)
    $g.DrawPath($pen, $inner)
    $pen.Dispose(); $inner.Dispose(); $p.Dispose()
    Save-Bgra $ctx "cell_active"
}

function Make-HoverTile() {
    $ctx = New-Bmp $Tile $Tile
    $g = $ctx.G
    $inset = 2.0 * $S
    $x = $inset / 2.0
    $y = [float]$inset
    $w = $Tile - $inset
    $hh = $Tile - $inset * 2
    $r = [Math]::Min($w, $hh) * 0.34
    $p = RoundRect $x $y $w $hh $r
    $g.FillPath((New-Object System.Drawing.SolidBrush($HOVER_BG)), $p)
    $pen = New-Object System.Drawing.Pen($HOVER_BD, 1.2)
    $g.DrawPath($pen, $p)
    $pen.Dispose(); $p.Dispose()
    Save-Bgra $ctx "cell_hover"
}

# ── 图标蒙版工具 ──────────────────────────────────────────────────────────────
function Make-Icon([string]$name, [scriptblock]$draw) {
    $ctx = New-Bmp $Tile $Tile
    $g = $ctx.G
    $size = 13.0 * $S
    $cx = $Tile / 2.0
    $cy = $Tile / 2.0
    $white = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::White)
    & $draw $g $cx $cy $size $white
    $white.Dispose()
    Save-Bgra $ctx $name
}

Make-BarBg
Make-HoverTile
Make-ActiveTile

# 设置：精致齿轮（8 齿 + 圆环中心镂空）
Make-Icon "icon_gear" {
    param($g, $cx, $cy, $size, $brush)
    $ringR = $size * 0.36
    $holeR = $size * 0.15
    $toothW = $size * 0.20
    $toothH = $size * 0.30
    # 8 个圆角齿
    for ($i = 0; $i -lt 8; $i++) {
        $ang = $i * 45.0 * [Math]::PI / 180.0
        $tx = $cx + [Math]::Cos($ang) * ($ringR * 1.06)
        $ty = $cy + [Math]::Sin($ang) * ($ringR * 1.06)
        $state = $g.Save()
        $g.TranslateTransform([float]$tx, [float]$ty)
        $g.RotateTransform([float]($i * 45.0))
        $tp = RoundRect ([float](-$toothW / 2)) ([float](-$toothH / 2)) ([float]$toothW) ([float]$toothH) ([float]($toothW * 0.32))
        $g.FillPath($brush, $tp)
        $tp.Dispose()
        $g.Restore($state)
    }
    $g.FillEllipse($brush, [float]($cx - $ringR), [float]($cy - $ringR), [float]($ringR * 2), [float]($ringR * 2))
    $g.CompositingMode = [System.Drawing.Drawing2D.CompositingMode]::SourceCopy
    $er = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(0, 0, 0, 0))
    $g.FillEllipse($er, [float]($cx - $holeR), [float]($cy - $holeR), [float]($holeR * 2), [float]($holeR * 2))
    $g.FillEllipse($er, [float]($cx - $ringR * 0.62), [float]($cy - $ringR * 0.62), [float]($ringR * 1.24), [float]($ringR * 1.24))
    $er.Dispose()
    $g.CompositingMode = [System.Drawing.Drawing2D.CompositingMode]::SourceOver
    # 重新画一个细圆环，保持中心镂空 + 环形本体
    $ringPen = New-Object System.Drawing.Pen([System.Drawing.Color]::White, [float]($size * 0.15))
    $g.DrawEllipse($ringPen, [float]($cx - $ringR * 0.86), [float]($cy - $ringR * 0.86), [float]($ringR * 1.72), [float]($ringR * 1.72))
    $ringPen.Dispose()
}

# ── 文字蒙版：中 / 英（加粗、按墨迹居中）──────────────────────────────────────
function Make-Glyph([string]$text, [string]$name, [double]$fontPx = 17.0, [System.Drawing.FontStyle]$style = [System.Drawing.FontStyle]::Bold) {
    $tmpSize = 160
    $tmp = New-Object System.Drawing.Bitmap($tmpSize, $tmpSize, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $tg = [System.Drawing.Graphics]::FromImage($tmp)
    $tg.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $tg.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit
    $sf = New-Object System.Drawing.StringFormat
    $sf.Alignment = [System.Drawing.StringAlignment]::Center
    $sf.LineAlignment = [System.Drawing.StringAlignment]::Center
    $f = New-Object System.Drawing.Font("Microsoft YaHei UI", ($fontPx * $S), $style, [System.Drawing.GraphicsUnit]::Pixel)
    $tg.DrawString($text, $f, [System.Drawing.Brushes]::White, (New-Object System.Drawing.RectangleF(0, 0, $tmpSize, $tmpSize)), $sf)
    $f.Dispose()
    $minX = $tmpSize; $maxX = -1; $minY = $tmpSize; $maxY = -1
    for ($y = 0; $y -lt $tmpSize; $y++) {
        for ($x = 0; $x -lt $tmpSize; $x++) {
            if ($tmp.GetPixel($x, $y).A -gt 20) {
                if ($x -lt $minX) { $minX = $x }
                if ($x -gt $maxX) { $maxX = $x }
                if ($y -lt $minY) { $minY = $y }
                if ($y -gt $maxY) { $maxY = $y }
            }
        }
    }
    $ctx = New-Bmp $Tile $Tile
    if ($maxX -ge $minX -and $maxY -ge $minY) {
        $inkW = $maxX - $minX + 1
        $inkH = $maxY - $minY + 1
        $dx = [int](($Tile - $inkW) / 2) - $minX
        $dy = [int](($Tile - $inkH) / 2) - $minY
        $ctx.G.DrawImage($tmp, (New-Object System.Drawing.Rectangle($dx, $dy, $tmpSize, $tmpSize)))
    }
    $tg.Dispose(); $tmp.Dispose()
    Save-Bgra $ctx $name
}

Make-Glyph "中" "glyph_zhong"
Make-Glyph "英" "glyph_ying"

# ── 符号面板图标：2×2 圆角方块（比 ※ 更现代易辨认）──────────────────────────
Make-Icon "glyph_symbol" {
    param($g, $cx, $cy, $size, $brush)
    $sq = $size * 0.36
    $gap = $size * 0.16
    $total = $sq * 2 + $gap
    $x0 = $cx - $total / 2
    $y0 = $cy - $total / 2
    $r = $sq * 0.26
    for ($row = 0; $row -lt 2; $row++) {
        for ($col = 0; $col -lt 2; $col++) {
            $p = RoundRect ($x0 + $col * ($sq + $gap)) ($y0 + $row * ($sq + $gap)) $sq $sq $r
            $g.FillPath($brush, $p)
            $p.Dispose()
        }
    }
}

# ── 全角 / 半角：满月 / 半月（白 + alpha 蒙版，运行时 tint）──────────────────
function Make-Moon([string]$name, [bool]$full, [double]$diaPx = 15.5, [double]$dxFrac = -0.40, [double]$dyFrac = 0.0) {
    $tmpSize = 120
    $tmp = New-Object System.Drawing.Bitmap($tmpSize, $tmpSize, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($tmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $d = $diaPx * $S
    $cx = $tmpSize / 2.0
    $cy = $tmpSize / 2.0
    $white = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::White)
    $g.FillEllipse($white, [float]($cx - $d / 2), [float]($cy - $d / 2), [float]$d, [float]$d)
    if (-not $full) {
        $g.CompositingMode = [System.Drawing.Drawing2D.CompositingMode]::SourceCopy
        $er = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(0, 0, 0, 0))
        $ed = $d * 1.02
        $ex = $cx + $d * $dxFrac
        $ey = $cy + $d * $dyFrac
        $g.FillEllipse($er, [float]($ex - $ed / 2), [float]($ey - $ed / 2), [float]$ed, [float]$ed)
        $er.Dispose()
        $g.CompositingMode = [System.Drawing.Drawing2D.CompositingMode]::SourceOver
    }
    $white.Dispose(); $g.Dispose()
    $minX = $tmpSize; $maxX = -1; $minY = $tmpSize; $maxY = -1
    for ($y = 0; $y -lt $tmpSize; $y++) {
        for ($x = 0; $x -lt $tmpSize; $x++) {
            if ($tmp.GetPixel($x, $y).A -gt 20) {
                if ($x -lt $minX) { $minX = $x }
                if ($x -gt $maxX) { $maxX = $x }
                if ($y -lt $minY) { $minY = $y }
                if ($y -gt $maxY) { $maxY = $y }
            }
        }
    }
    $ctx = New-Bmp $Tile $Tile
    if ($maxX -ge $minX -and $maxY -ge $minY) {
        $inkW = $maxX - $minX + 1
        $inkH = $maxY - $minY + 1
        $dx = [int](($Tile - $inkW) / 2) - $minX
        $dy = [int](($Tile - $inkH) / 2) - $minY
        $ctx.G.DrawImage($tmp, (New-Object System.Drawing.Rectangle($dx, $dy, $tmpSize, $tmpSize)))
    }
    $tmp.Dispose()
    Save-Bgra $ctx $name
}

Make-Moon "glyph_quan" $true 15.2
Make-Moon "glyph_ban" $false 17.0 -0.283 -0.283

# ── 标点格：按墨迹并排 ────────────────────────────────────────────────────────
function Render-Ink([string]$text, [double]$fontPx, [System.Drawing.FontStyle]$style = [System.Drawing.FontStyle]::Regular) {
    $sz = 160
    $tmp = New-Object System.Drawing.Bitmap($sz, $sz, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($tmp)
    $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit
    $sf = New-Object System.Drawing.StringFormat
    $sf.Alignment = [System.Drawing.StringAlignment]::Center
    $sf.LineAlignment = [System.Drawing.StringAlignment]::Center
    $f = New-Object System.Drawing.Font("Microsoft YaHei UI", ($fontPx * $S), $style, [System.Drawing.GraphicsUnit]::Pixel)
    $g.DrawString($text, $f, [System.Drawing.Brushes]::White, (New-Object System.Drawing.RectangleF(0, 0, $sz, $sz)), $sf)
    $f.Dispose(); $g.Dispose()
    $minX = $sz; $maxX = -1; $minY = $sz; $maxY = -1
    for ($y = 0; $y -lt $sz; $y++) {
        for ($x = 0; $x -lt $sz; $x++) {
            if ($tmp.GetPixel($x, $y).A -gt 20) {
                if ($x -lt $minX) { $minX = $x }
                if ($x -gt $maxX) { $maxX = $x }
                if ($y -lt $minY) { $minY = $y }
                if ($y -gt $maxY) { $maxY = $y }
            }
        }
    }
    if ($maxX -lt $minX) { $tmp.Dispose(); return @{ Bmp = $null; W = 0; H = 0 } }
    $w = $maxX - $minX + 1
    $h = $maxY - $minY + 1
    $tight = New-Object System.Drawing.Bitmap($w, $h, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $tg = [System.Drawing.Graphics]::FromImage($tight)
    $tg.DrawImage(
        $tmp,
        (New-Object System.Drawing.Rectangle(0, 0, $w, $h)),
        (New-Object System.Drawing.Rectangle($minX, $minY, $w, $h)),
        [System.Drawing.GraphicsUnit]::Pixel)
    $tg.Dispose(); $tmp.Dispose()
    return @{ Bmp = $tight; W = $w; H = $h }
}

function Make-PunctGlyph([string]$a, [string]$b, [string]$name, [double]$fontPx = 20.5, [int]$gap = 3) {
    $ia = Render-Ink $a $fontPx
    $ib = Render-Ink $b $fontPx
    if ($ia.W -eq 0 -or $ib.W -eq 0) { throw "标点字形渲染失败: $a / $b" }
    $totalW = $ia.W + $gap + $ib.W
    $totalH = [Math]::Max($ia.H, $ib.H)
    $x0 = [int](($Tile - $totalW) / 2)
    $y0 = [int](($Tile - $totalH) / 2)
    $ctx = New-Bmp $Tile $Tile
    $ctx.G.DrawImage($ia.Bmp, $x0, $y0 + [int](($totalH - $ia.H) / 2))
    $ctx.G.DrawImage($ib.Bmp, $x0 + $ia.W + $gap, $y0 + [int](($totalH - $ib.H) / 2))
    $ia.Bmp.Dispose(); $ib.Bmp.Dispose()
    Save-Bgra $ctx $name
}

Make-PunctGlyph "，" "。" "glyph_punct_cn"
Make-PunctGlyph "," "." "glyph_punct_en"

Get-ChildItem $out -Filter *.bin | Select-Object Name, Length
Write-Output "assets generated -> $out"
