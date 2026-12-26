//! Drawing and input plumbing shared by the settings window and the tray flyout.
//!
//! Both windows paint every pixel themselves: shapes through GDI+, which draws
//! them anti-aliased, and text through GDI, which renders Segoe UI with ClearType
//! exactly as the rest of Windows does. Everything is laid out in logical pixels
//! (96 dots per inch) and scaled to the window's real DPI as it is drawn, so a
//! layout is written once and stays sharp on any display.

use std::cell::RefCell;
use std::ffi::c_void;

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT, SIZE};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, DeleteDC,
    DeleteObject, DrawTextW, EndPaint, GetTextExtentPoint32W, GetTextFaceW, SelectObject,
    SetBkMode, SetTextColor, CLEARTYPE_QUALITY, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
    DT_RIGHT, DT_SINGLELINE, DT_VCENTER, HDC, HFONT, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath,
    GdipDeletePen, GdipDrawArc, GdipDrawEllipse, GdipDrawLine, GdipDrawPath, GdipFillEllipse,
    GdipFillPath, GdipFillRectangle, GdipGetDC, GdipGraphicsClear, GdipReleaseDC, GdipSetPenEndCap,
    GdipSetPenStartCap, GdipSetPixelOffsetMode, GdipSetSmoothingMode, GdiplusStartup,
    GdiplusStartupInput, GdiplusStartupOutput, GpBrush, GpGraphics, GpPath, GpPen, LineCapRound,
    PixelOffsetModeHalf, SmoothingModeAntiAlias8x8, UnitPixel,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;

use super::win32::to_wide;

// ---------------------------------------------------------------------------
// Colours
// ---------------------------------------------------------------------------

/// A colour scheme. Every colour is written `0xRRGGBB`.
#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: u32,
    pub surface: u32,
    pub hover: u32,
    pub pressed: u32,
    pub border: u32,
    pub track: u32,
    pub text: u32,
    pub muted: u32,
    /// Text on something that cannot be used right now.
    pub faint: u32,
    pub sun: u32,
    pub sun_ink: u32,
    pub sun_glyph: u32,
    pub moon: u32,
    pub moon_ink: u32,
    pub primary: u32,
    pub primary_hover: u32,
    pub on_primary: u32,
    pub segment_on: u32,
    pub focus: u32,
    /// A cell that says "light": background, text, outline.
    pub light_cell: (u32, u32, u32),
    /// A cell that says "dark": background, text, outline.
    pub dark_cell: (u32, u32, u32),
}

pub const LIGHT: Palette = Palette {
    dark: false,
    bg: 0xF5F6F8,
    surface: 0xFFFFFF,
    hover: 0xEEF0F4,
    pressed: 0xE4E7ED,
    border: 0xE2E4EA,
    track: 0xE9EBF0,
    text: 0x15171C,
    muted: 0x596070,
    faint: 0x9AA0AC,
    sun: 0xF0A040,
    sun_ink: 0x8A5300,
    sun_glyph: 0xC77A12,
    moon: 0x5B5BD6,
    moon_ink: 0x4447B8,
    primary: 0x4B4FC9,
    primary_hover: 0x3F43B5,
    on_primary: 0xFFFFFF,
    segment_on: 0xFFFFFF,
    focus: 0x4B4FC9,
    light_cell: (0xFFF4E2, 0x7A4A00, 0xF3D6A6),
    dark_cell: (0x2B2D6E, 0xE6E7FF, 0x2B2D6E),
};

pub const DARK: Palette = Palette {
    dark: true,
    bg: 0x111217,
    surface: 0x1A1C23,
    hover: 0x24262F,
    pressed: 0x2C2F3A,
    border: 0x2C2F3A,
    track: 0x24262F,
    text: 0xECEDF2,
    muted: 0xA2A7B4,
    faint: 0x60656F,
    sun: 0xF0A040,
    sun_ink: 0xF5B867,
    sun_glyph: 0xC77A12,
    moon: 0x5B5BD6,
    moon_ink: 0xA9ABF7,
    primary: 0x8F93F5,
    primary_hover: 0xA3A6F7,
    on_primary: 0x0E0F14,
    segment_on: 0x353845,
    focus: 0x8F93F5,
    light_cell: (0x3A2C14, 0xF5C98A, 0x5A4220),
    dark_cell: (0x2B2D6E, 0xE6E7FF, 0x3A3D85),
};

pub fn palette(dark: bool) -> Palette {
    if dark {
        DARK
    } else {
        LIGHT
    }
}

fn argb(colour: u32) -> u32 {
    0xFF00_0000 | colour
}

/// GDI wants `0x00BBGGRR`.
pub fn colorref(colour: u32) -> u32 {
    ((colour & 0xFF) << 16) | (colour & 0xFF00) | ((colour >> 16) & 0xFF)
}

// ---------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------

/// A rectangle in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn centre(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    pub fn inset(&self, dx: f32, dy: f32) -> Rect {
        Rect::new(
            self.x + dx,
            self.y + dy,
            self.w - 2.0 * dx,
            self.h - 2.0 * dy,
        )
    }
}

/// How much bigger than 96 DPI the window is drawn.
pub fn scale_of(window: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(window) };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

/// The pointer position carried by a mouse message, in logical pixels.
pub fn pointer(lparam: LPARAM, scale: f32) -> (f32, f32) {
    let x = (lparam & 0xffff) as i16 as f32;
    let y = ((lparam >> 16) & 0xffff) as i16 as f32;
    (x / scale, y / scale)
}

pub fn shift_down() -> bool {
    unsafe { GetKeyState(VK_SHIFT as i32) < 0 }
}

/// Sent when the pointer leaves a window that asked with `track_leave`. It is
/// declared in the Controls header, which Twilight does not otherwise need.
pub const WM_MOUSELEAVE: u32 = 0x02A3;

/// Asks for `WM_MOUSELEAVE`, so a hover highlight can be taken off again.
pub fn track_leave(window: HWND) {
    let mut track = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: window,
        dwHoverTime: 0,
    };
    unsafe { TrackMouseEvent(&mut track) };
}

// ---------------------------------------------------------------------------
// Windows chrome
// ---------------------------------------------------------------------------

/// Matches the title bar to the window's own colours: dark when the window is
/// dark, and on Windows 11 the exact background colour.
pub fn style_caption(window: HWND, palette: &Palette) {
    let dark: i32 = palette.dark as i32;
    let caption = colorref(palette.bg);
    unsafe {
        DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &dark as *const i32 as *const c_void,
            4,
        );
        // Ignored before Windows 11, which keeps the stock caption colour.
        DwmSetWindowAttribute(
            window,
            DWMWA_CAPTION_COLOR as u32,
            &caption as *const u32 as *const c_void,
            4,
        );
    }
}

/// Gives a borderless popup the rounded corners Windows 11 uses for flyouts.
pub fn round_corners(window: HWND) {
    let preference = DWMWCP_ROUND;
    unsafe {
        DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &preference as *const i32 as *const c_void,
            4,
        )
    };
}

// ---------------------------------------------------------------------------
// GDI+
// ---------------------------------------------------------------------------

thread_local! {
    static STARTED: RefCell<bool> = const { RefCell::new(false) };
}

/// Starts GDI+. It stays up for the life of the process.
pub fn start() {
    STARTED.with(|started| {
        if *started.borrow() {
            return;
        }
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 1,
        };
        let mut output: GdiplusStartupOutput = unsafe { std::mem::zeroed() };
        let mut token = 0usize;
        if unsafe { GdiplusStartup(&mut token, &input, &mut output) } == 0 {
            *started.borrow_mut() = true;
        }
    });
}

// ---------------------------------------------------------------------------
// Fonts
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Face {
    /// For body text and labels.
    Text,
    /// For large type: headings and times.
    Display,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Font {
    pub size: f32,
    pub weight: u32,
    pub face: Face,
}

impl Font {
    pub const fn text(size: f32, weight: u32) -> Font {
        Font {
            size,
            weight,
            face: Face::Text,
        }
    }

    pub const fn display(size: f32, weight: u32) -> Font {
        Font {
            size,
            weight,
            face: Face::Display,
        }
    }
}

pub const REGULAR: u32 = 400;
pub const MEDIUM: u32 = 500;
pub const SEMIBOLD: u32 = 600;
pub const BOLD: u32 = 700;

struct FontCache {
    faces: Option<(Vec<u16>, Vec<u16>)>,
    fonts: Vec<(Font, u32, HFONT)>,
}

thread_local! {
    static FONTS: RefCell<FontCache> = const {
        RefCell::new(FontCache { faces: None, fonts: Vec::new() })
    };
}

/// Segoe UI Variable on Windows 11; Segoe UI, which every supported Windows has,
/// where it is missing.
fn faces() -> (Vec<u16>, Vec<u16>) {
    let text = if face_exists("Segoe UI Variable Text") {
        "Segoe UI Variable Text"
    } else {
        "Segoe UI"
    };
    let display = if face_exists("Segoe UI Variable Display") {
        "Segoe UI Variable Display"
    } else {
        "Segoe UI"
    };
    (to_wide(text), to_wide(display))
}

/// Whether GDI hands back the face that was asked for, rather than a stand-in.
fn face_exists(name: &str) -> bool {
    let wide = to_wide(name);
    unsafe {
        let font = CreateFontW(
            -12,
            0,
            0,
            0,
            REGULAR as i32,
            0,
            0,
            0,
            1,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            wide.as_ptr(),
        );
        if font.is_null() {
            return false;
        }
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let previous = SelectObject(dc, font as _);
        let mut found = [0u16; 64];
        let length = GetTextFaceW(dc, found.len() as i32, found.as_mut_ptr());
        SelectObject(dc, previous);
        DeleteDC(dc);
        DeleteObject(font as _);

        let length = (length.max(1) as usize - 1).min(found.len());
        String::from_utf16_lossy(&found[..length]).eq_ignore_ascii_case(name)
    }
}

/// The GDI font for `font` at `scale`, created once and kept.
fn hfont(font: Font, scale: f32) -> HFONT {
    let key = (scale * 1000.0).round() as u32;
    FONTS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((_, _, handle)) = cache
            .fonts
            .iter()
            .find(|(wanted, at, _)| *wanted == font && *at == key)
        {
            return *handle;
        }
        if cache.faces.is_none() {
            cache.faces = Some(faces());
        }
        let (text, display) = cache.faces.as_ref().unwrap();
        let face = match font.face {
            Face::Text => text.as_ptr(),
            Face::Display => display.as_ptr(),
        };
        let handle = unsafe {
            CreateFontW(
                -((font.size * scale).round() as i32),
                0,
                0,
                0,
                font.weight as i32,
                0,
                0,
                0,
                1,
                0,
                0,
                CLEARTYPE_QUALITY as u32,
                0,
                face,
            )
        };
        cache.fonts.push((font, key, handle));
        handle
    })
}

/// The width of `text` in logical pixels.
pub fn measure(text: &str, font: Font, scale: f32) -> f32 {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut size = SIZE { cx: 0, cy: 0 };
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let previous = SelectObject(dc, hfont(font, scale) as _);
        GetTextExtentPoint32W(dc, wide.as_ptr(), wide.len() as i32, &mut size);
        SelectObject(dc, previous);
        DeleteDC(dc);
    }
    size.cx as f32 / scale
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Centre,
    Right,
}

/// Something to draw on, in logical pixels.
pub struct Canvas {
    graphics: *mut GpGraphics,
    pub scale: f32,
}

/// Paints a window off-screen and copies the result in one go, so nothing
/// flickers while it is being dragged or hovered.
pub fn paint(window: HWND, background: u32, draw: impl FnOnce(&Canvas)) {
    let mut paint: PAINTSTRUCT = unsafe { std::mem::zeroed() };
    let window_dc = unsafe { BeginPaint(window, &mut paint) };
    let mut client: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(window, &mut client) };
    let (width, height) = (client.right.max(1), client.bottom.max(1));

    unsafe {
        let memory = CreateCompatibleDC(window_dc);
        let bitmap = CreateCompatibleBitmap(window_dc, width, height);
        let previous = SelectObject(memory, bitmap as _);

        let mut graphics: *mut GpGraphics = std::ptr::null_mut();
        if GdipCreateFromHDC(memory, &mut graphics) == 0 {
            GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias8x8);
            GdipSetPixelOffsetMode(graphics, PixelOffsetModeHalf);
            GdipGraphicsClear(graphics, argb(background));
            let canvas = Canvas {
                graphics,
                scale: scale_of(window),
            };
            draw(&canvas);
            GdipDeleteGraphics(graphics);
        }

        BitBlt(window_dc, 0, 0, width, height, memory, 0, 0, SRCCOPY);
        SelectObject(memory, previous);
        DeleteObject(bitmap as _);
        DeleteDC(memory);
        EndPaint(window, &paint);
    }
}

impl Canvas {
    fn s(&self, value: f32) -> f32 {
        value * self.scale
    }

    fn with_brush(&self, colour: u32, use_brush: impl FnOnce(*mut GpBrush)) {
        let mut brush = std::ptr::null_mut();
        unsafe {
            if GdipCreateSolidFill(argb(colour), &mut brush) == 0 {
                use_brush(brush as *mut GpBrush);
                GdipDeleteBrush(brush as *mut GpBrush);
            }
        }
    }

    fn with_pen(&self, colour: u32, width: f32, round: bool, use_pen: impl FnOnce(*mut GpPen)) {
        let mut pen = std::ptr::null_mut();
        unsafe {
            if GdipCreatePen1(argb(colour), self.s(width), UnitPixel, &mut pen) == 0 {
                if round {
                    GdipSetPenStartCap(pen, LineCapRound);
                    GdipSetPenEndCap(pen, LineCapRound);
                }
                use_pen(pen);
                GdipDeletePen(pen);
            }
        }
    }

    fn rounded_path(&self, r: Rect, radius: f32) -> *mut GpPath {
        let mut path = std::ptr::null_mut();
        unsafe {
            if GdipCreatePath(FillModeAlternate, &mut path) != 0 {
                return std::ptr::null_mut();
            }
            let (x, y, w, h) = (self.s(r.x), self.s(r.y), self.s(r.w), self.s(r.h));
            let d = (self.s(radius) * 2.0).min(w).min(h).max(0.01);
            GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
            GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
            GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(path);
        }
        path
    }

    pub fn fill(&self, r: Rect, colour: u32) {
        self.with_brush(colour, |brush| unsafe {
            GdipFillRectangle(
                self.graphics,
                brush,
                self.s(r.x),
                self.s(r.y),
                self.s(r.w),
                self.s(r.h),
            );
        });
    }

    pub fn round_rect(&self, r: Rect, radius: f32, colour: u32) {
        let path = self.rounded_path(r, radius);
        if path.is_null() {
            return;
        }
        self.with_brush(colour, |brush| unsafe {
            GdipFillPath(self.graphics, brush, path);
        });
        unsafe { GdipDeletePath(path) };
    }

    /// An outline drawn just inside `r`.
    pub fn round_outline(&self, r: Rect, radius: f32, colour: u32, width: f32) {
        let inner = r.inset(width / 2.0, width / 2.0);
        let path = self.rounded_path(inner, (radius - width / 2.0).max(0.0));
        if path.is_null() {
            return;
        }
        self.with_pen(colour, width, false, |pen| unsafe {
            GdipDrawPath(self.graphics, pen, path);
        });
        unsafe { GdipDeletePath(path) };
    }

    /// A filled card with a hairline border.
    pub fn card(&self, r: Rect, radius: f32, fill: u32, border: u32) {
        self.round_rect(r, radius, fill);
        self.round_outline(r, radius, border, 1.0);
    }

    pub fn circle(&self, cx: f32, cy: f32, radius: f32, colour: u32) {
        self.with_brush(colour, |brush| unsafe {
            GdipFillEllipse(
                self.graphics,
                brush,
                self.s(cx - radius),
                self.s(cy - radius),
                self.s(radius * 2.0),
                self.s(radius * 2.0),
            );
        });
    }

    pub fn ring(&self, cx: f32, cy: f32, radius: f32, colour: u32, width: f32) {
        self.with_pen(colour, width, false, |pen| unsafe {
            GdipDrawEllipse(
                self.graphics,
                pen,
                self.s(cx - radius),
                self.s(cy - radius),
                self.s(radius * 2.0),
                self.s(radius * 2.0),
            );
        });
    }

    /// An arc of a circle. Angles are in degrees, clockwise from three o'clock.
    #[allow(clippy::too_many_arguments)]
    pub fn arc(
        &self,
        cx: f32,
        cy: f32,
        radius: f32,
        start: f32,
        sweep: f32,
        colour: u32,
        width: f32,
    ) {
        if sweep.abs() < 0.01 {
            return;
        }
        self.with_pen(colour, width, false, |pen| unsafe {
            GdipDrawArc(
                self.graphics,
                pen,
                self.s(cx - radius),
                self.s(cy - radius),
                self.s(radius * 2.0),
                self.s(radius * 2.0),
                start,
                sweep,
            );
        });
    }

    /// A filled half disc, flat side vertical: the right half when `right`.
    pub fn half_disc(&self, cx: f32, cy: f32, radius: f32, right: bool, colour: u32) {
        let mut path = std::ptr::null_mut();
        unsafe {
            if GdipCreatePath(FillModeAlternate, &mut path) != 0 {
                return;
            }
            let start = if right { 270.0 } else { 90.0 };
            GdipAddPathArc(
                path,
                self.s(cx - radius),
                self.s(cy - radius),
                self.s(radius * 2.0),
                self.s(radius * 2.0),
                start,
                180.0,
            );
            GdipClosePathFigure(path);
        }
        self.with_brush(colour, |brush| unsafe {
            GdipFillPath(self.graphics, brush, path);
        });
        unsafe { GdipDeletePath(path) };
    }

    #[allow(clippy::too_many_arguments)]
    pub fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, colour: u32, width: f32) {
        self.with_pen(colour, width, true, |pen| unsafe {
            GdipDrawLine(
                self.graphics,
                pen,
                self.s(x1),
                self.s(y1),
                self.s(x2),
                self.s(y2),
            );
        });
    }

    /// One line of text, vertically centred in `r` and cut short with an
    /// ellipsis if it does not fit.
    pub fn text(&self, r: Rect, content: &str, font: Font, colour: u32, align: Align) {
        let wide: Vec<u16> = content.encode_utf16().collect();
        let mut area = RECT {
            left: self.s(r.x).round() as i32,
            top: self.s(r.y).round() as i32,
            right: self.s(r.right()).round() as i32,
            bottom: self.s(r.bottom()).round() as i32,
        };
        let horizontal = match align {
            Align::Left => DT_LEFT,
            Align::Centre => DT_CENTER,
            Align::Right => DT_RIGHT,
        };
        unsafe {
            let mut dc: HDC = std::ptr::null_mut();
            if GdipGetDC(self.graphics, &mut dc) != 0 {
                return;
            }
            let previous = SelectObject(dc, hfont(font, self.scale) as _);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, colorref(colour));
            DrawTextW(
                dc,
                wide.as_ptr(),
                wide.len() as i32,
                &mut area,
                horizontal | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            SelectObject(dc, previous);
            GdipReleaseDC(self.graphics, dc);
        }
    }

    pub fn measure(&self, content: &str, font: Font) -> f32 {
        measure(content, font, self.scale)
    }

    // -- Pictures ------------------------------------------------------------

    /// Twilight's mark: a disc, half sun and half moon.
    pub fn logo(&self, cx: f32, cy: f32, radius: f32, palette: &Palette) {
        self.half_disc(cx, cy, radius, false, palette.sun);
        self.half_disc(cx, cy, radius, true, palette.moon);
    }

    /// A sun: a small ring with eight rays.
    pub fn sun(&self, cx: f32, cy: f32, size: f32, colour: u32) {
        let stroke = (size / 10.0).max(1.4);
        let core = size * 0.2;
        self.ring(cx, cy, core, colour, stroke);
        for step in 0..8 {
            let angle = step as f32 * std::f32::consts::FRAC_PI_4;
            let (sin, cos) = angle.sin_cos();
            let inner = size * 0.34;
            let outer = size * 0.47;
            self.line(
                cx + cos * inner,
                cy + sin * inner,
                cx + cos * outer,
                cy + sin * outer,
                colour,
                stroke,
            );
        }
    }

    /// A crescent moon, cut out of `behind`.
    pub fn moon(&self, cx: f32, cy: f32, size: f32, colour: u32, behind: u32) {
        let radius = size * 0.4;
        self.circle(cx, cy, radius, colour);
        self.circle(
            cx + radius * 0.55,
            cy - radius * 0.45,
            radius * 0.82,
            behind,
        );
    }

    /// A cog, for "settings": a toothed disc with a hole cut out of `behind`.
    pub fn gear(&self, cx: f32, cy: f32, size: f32, colour: u32, behind: u32) {
        let tooth = size * 0.17;
        for step in 0..8 {
            let angle = step as f32 * std::f32::consts::FRAC_PI_4;
            let (sin, cos) = angle.sin_cos();
            self.with_pen(colour, tooth, false, |pen| unsafe {
                GdipDrawLine(
                    self.graphics,
                    pen,
                    self.s(cx + cos * size * 0.25),
                    self.s(cy + sin * size * 0.25),
                    self.s(cx + cos * size * 0.47),
                    self.s(cy + sin * size * 0.47),
                );
            });
        }
        self.circle(cx, cy, size * 0.34, colour);
        self.circle(cx, cy, size * 0.14, behind);
    }

    /// An eye, for "preview".
    pub fn eye(&self, cx: f32, cy: f32, size: f32, colour: u32) {
        let stroke = (size / 9.0).max(1.4);
        self.with_pen(colour, stroke, true, |pen| unsafe {
            GdipDrawEllipse(
                self.graphics,
                pen,
                self.s(cx - size * 0.48),
                self.s(cy - size * 0.28),
                self.s(size * 0.96),
                self.s(size * 0.56),
            );
        });
        self.ring(cx, cy, size * 0.14, colour, stroke);
    }

    pub fn minus(&self, cx: f32, cy: f32, size: f32, colour: u32) {
        self.line(cx - size / 2.0, cy, cx + size / 2.0, cy, colour, 1.6);
    }

    pub fn plus(&self, cx: f32, cy: f32, size: f32, colour: u32) {
        self.minus(cx, cy, size, colour);
        self.line(cx, cy - size / 2.0, cx, cy + size / 2.0, colour, 1.6);
    }

    /// An on/off switch, 44 by 24 at its natural size.
    pub fn switch(&self, r: Rect, on: bool, hovered: bool, palette: &Palette) {
        let radius = r.h / 2.0;
        if on {
            let fill = if hovered {
                palette.primary_hover
            } else {
                palette.primary
            };
            self.round_rect(r, radius, fill);
        } else {
            let fill = if hovered {
                palette.hover
            } else {
                palette.track
            };
            self.round_rect(r, radius, fill);
            self.round_outline(r, radius, palette.border, 1.0);
        }
        let knob = r.h / 2.0 - 2.0;
        let x = if on {
            r.right() - 2.0 - knob
        } else {
            r.x + 2.0 + knob
        };
        let colour = if on && palette.dark {
            palette.on_primary
        } else {
            0xFFFFFF
        };
        if !on && !palette.dark {
            // A white knob on a pale track needs an edge to be seen.
            self.circle(x, r.y + r.h / 2.0 + 0.5, knob + 0.5, palette.border);
        }
        self.circle(x, r.y + r.h / 2.0, knob, colour);
    }

    /// The keyboard focus ring, drawn just outside `r`.
    pub fn focus_ring(&self, r: Rect, radius: f32, palette: &Palette) {
        self.round_outline(r.inset(-3.0, -3.0), radius + 3.0, palette.focus, 2.0);
    }
}

// ---------------------------------------------------------------------------
// Words
// ---------------------------------------------------------------------------

const SECS_PER_DAY: i64 = 86_400;

/// A time of day as a clock face shows it: `7:00 AM`, `12:30 PM`.
pub fn clock(seconds: i64) -> String {
    let seconds = seconds.rem_euclid(SECS_PER_DAY);
    let hour = seconds / 3600;
    let minute = seconds % 3600 / 60;
    format!("{}:{minute:02} {}", clock_hour(hour), meridiem(hour))
}

/// The hour as a clock face shows it, where midnight and noon are both twelve.
pub fn clock_hour(hour: i64) -> i64 {
    match hour.rem_euclid(12) {
        0 => 12,
        other => other,
    }
}

pub fn meridiem(hour: i64) -> &'static str {
    if hour.rem_euclid(24) < 12 {
        "AM"
    } else {
        "PM"
    }
}

/// A wait, rounded up to the minute: `8h 12m`, `45m`.
pub fn countdown(seconds: i64) -> String {
    let minutes = (seconds.max(0) + 59) / 60;
    let (hours, minutes) = (minutes / 60, minutes % 60);
    if hours == 0 {
        format!("{minutes}m")
    } else if minutes == 0 {
        format!("{hours}h")
    } else {
        format!("{hours}h {minutes}m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_reads_as_a_clock_face() {
        assert_eq!(clock(0), "12:00 AM");
        assert_eq!(clock(7 * 3600), "7:00 AM");
        assert_eq!(clock(12 * 3600 + 30 * 60), "12:30 PM");
        assert_eq!(clock(19 * 3600), "7:00 PM");
        assert_eq!(clock(23 * 3600 + 59 * 60), "11:59 PM");
        assert_eq!(clock(SECS_PER_DAY), "12:00 AM");
    }

    #[test]
    fn a_wait_rounds_up_to_the_minute() {
        assert_eq!(countdown(0), "0m");
        assert_eq!(countdown(1), "1m");
        assert_eq!(countdown(45 * 60), "45m");
        assert_eq!(countdown(3600), "1h");
        assert_eq!(countdown(8 * 3600 + 12 * 60), "8h 12m");
        assert_eq!(countdown(8 * 3600 + 11 * 60 + 1), "8h 12m");
    }

    #[test]
    fn colours_swap_into_gdi_order() {
        assert_eq!(colorref(0x112233), 0x332211);
    }
}
