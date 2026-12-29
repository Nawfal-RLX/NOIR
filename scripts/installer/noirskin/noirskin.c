/*
 * noirskin: the look of the NOIR installer and uninstaller, as an NSIS plugin (32-bit, Unicode).
 *
 * NSIS draws its pages with the plain Windows controls. This plugin leaves every control and every page logic as it
 * is (so installing, upgrading, uninstalling and the command line all behave the way the stock installer does) and
 * changes only how things are painted:
 *
 *   - the window and its pages are dark (the NOIR palette), the footer is a band of its own, the title bar is dark
 *     where Windows allows it
 *   - buttons, check boxes, radio buttons and group boxes are drawn by this plugin: rounded, anti-aliased, a purple
 *     primary button, round "previous / next" buttons for the slideshow
 *   - the progress bar, the folder box and the install log are dark with a purple accent
 *   - NoirPicture, a control that shows a PNG with smooth scaling and rounded corners (the slideshow, the sidebar
 *     and the header art are pictures of this kind)
 *
 * It draws with GDI+ (loaded at run time; if it cannot be loaded the shapes fall back to plain GDI, and if the plugin
 * itself fails to do anything the installer still works, only with the system look). It never touches the files, the
 * registry or the network.
 *
 * Plugin functions (all arguments are text, as in every NSIS plugin; sizes are in pixels at 96 DPI, scaled here):
 *   noirskin::Init                        start: fonts, brushes, GDI+; skins the installer window ($HWNDPARENT)
 *   noirskin::Skin    hwnd                skin every control below `hwnd` that is not skinned yet (call per page)
 *   noirskin::Size    width height        client size of the installer window; centres it on the screen it is on
 *   noirskin::Chrome  headerHeight footerHeight   the header band (0 = none) and the footer band
 *   noirskin::Place   hwnd x y w h        move and size a control (parent-relative, 96 DPI pixels)
 *   noirskin::Style   hwnd name           text style of a label: title lead body muted faint accent link brand ...
 *   noirskin::Role    hwnd name           button role: primary secondary prev next
 *   noirskin::Picture parent file x y w h radius border   -> pushes the hwnd of a new picture control
 *   noirskin::Scale                       -> pushes the scale in percent (100, 125, 150 ...)
 *   noirskin::Dump    file                writes the tree of windows below the installer window (a debugging aid)
 */
#define WIN32_LEAN_AND_MEAN
#define UNICODE
#define _UNICODE
#define WINVER 0x0601
#define _WIN32_WINNT 0x0601
#include <windows.h>
#include <commctrl.h>
#include <stdio.h>
#include <string.h>
#include <wchar.h>
#include "noirskin.h"

/* ------------------------------------------------------------------------------------------------------------------ */
/* plugin interface                                                                                                   */
/* ------------------------------------------------------------------------------------------------------------------ */

static HINSTANCE g_hInst;
static stack_t **g_stacktop;
static wchar_t *g_variables;
static int g_stringsize;

#define EXDLL_INIT()                  \
  {                                   \
    g_stringsize = string_size;       \
    g_stacktop = stacktop;            \
    g_variables = variables;          \
  }

static int pop_string(wchar_t *str, int max) {
  stack_t *th;
  if (!g_stacktop || !*g_stacktop) return 1;
  th = *g_stacktop;
  if (str) {
    wcsncpy(str, th->text, max - 1);
    str[max - 1] = 0;
  }
  *g_stacktop = th->next;
  GlobalFree((HGLOBAL)th);
  return 0;
}
static void push_string(const wchar_t *str) {
  stack_t *th;
  if (!g_stacktop) return;
  th = (stack_t *)GlobalAlloc(GPTR, sizeof(stack_t) + g_stringsize * sizeof(wchar_t));
  wcsncpy(th->text, str, g_stringsize - 1);
  th->next = *g_stacktop;
  *g_stacktop = th;
}
static int to_int(const wchar_t *s) {
  int v = 0, sign = 1;
  if (*s == L'-') {
    sign = -1;
    s++;
  } else if (*s == L'+') {
    s++;
  }
  if (s[0] == L'0' && (s[1] == L'x' || s[1] == L'X')) {
    s += 2;
    while (*s) {
      int d = (*s >= L'0' && *s <= L'9') ? *s - L'0' : (*s >= L'a' && *s <= L'f') ? *s - L'a' + 10 : (*s >= L'A' && *s <= L'F') ? *s - L'A' + 10 : -1;
      if (d < 0) break;
      v = v * 16 + d;
      s++;
    }
    return v * sign;
  }
  while (*s >= L'0' && *s <= L'9') v = v * 10 + (*s++ - L'0');
  return v * sign;
}
static int pop_int(void) {
  wchar_t buf[64];
  if (pop_string(buf, 64)) return 0;
  return to_int(buf);
}
static HWND pop_hwnd(void) { return (HWND)(INT_PTR)pop_int(); }

/* ------------------------------------------------------------------------------------------------------------------ */
/* palette (the same family as the application: src/styles/tokens.css)                                                */
/* ------------------------------------------------------------------------------------------------------------------ */

#define C_BG RGB(0x09, 0x09, 0x10)
#define C_FOOTER RGB(0x0c, 0x0c, 0x16)
#define C_SURFACE RGB(0x16, 0x16, 0x24)
#define C_SURFACE2 RGB(0x1f, 0x1f, 0x33)
#define C_SURFACE3 RGB(0x29, 0x29, 0x42)
#define C_LINE RGB(0x1e, 0x1e, 0x2e)
#define C_LINE2 RGB(0x37, 0x37, 0x52)
#define C_TEXT RGB(0xec, 0xea, 0xf6)
#define C_TEXT2 RGB(0xa9, 0xa7, 0xbe)
#define C_TEXT3 RGB(0x83, 0x81, 0xa0)
#define C_ACCENT RGB(0x7c, 0x3a, 0xed)
#define C_ACCENT_H RGB(0x8b, 0x5c, 0xf6)
#define C_ACCENT_D RGB(0x6a, 0x2c, 0xd0)
#define C_ACCENT_T RGB(0xa7, 0x8b, 0xfa)

#define ARGB(c, a) (((DWORD)(a) << 24) | ((DWORD)GetRValue(c) << 16) | ((DWORD)GetGValue(c) << 8) | (DWORD)GetBValue(c))

/* ------------------------------------------------------------------------------------------------------------------ */
/* state                                                                                                              */
/* ------------------------------------------------------------------------------------------------------------------ */

enum { ROLE_AUTO = 0, ROLE_PRIMARY, ROLE_SECONDARY, ROLE_PREV, ROLE_NEXT };
enum { ST_DEFAULT = 0, ST_TITLE, ST_LEAD, ST_BODY, ST_MUTED, ST_FAINT, ST_ACCENT, ST_LINK, ST_BRAND, ST_HEAD_TITLE, ST_HEAD_SUB, ST_COUNTER, ST_CAP_TITLE, ST_CAP, ST_DESC, ST_COUNT };

static HWND g_main;
static int g_dpi = 96;
static int g_headerH, g_footerH; /* device pixels */
static HFONT g_font[ST_COUNT], g_fontLinkHover, g_fontButton;
static HBRUSH g_brBg, g_brFooter, g_brSurface;
static ATOM g_pictureClass;
static int g_ready;

#define S(v) MulDiv((v), g_dpi, 96)

static const wchar_t *PROP_OLD = L"noirskin.old";
static const wchar_t *PROP_ROLE = L"noirskin.role";
static const wchar_t *PROP_STYLE = L"noirskin.style";
static const wchar_t *PROP_HOVER = L"noirskin.hover";
static const wchar_t *PROP_DONE = L"noirskin.done";

/* ------------------------------------------------------------------------------------------------------------------ */
/* GDI+ (flat API, loaded at run time)                                                                                */
/* ------------------------------------------------------------------------------------------------------------------ */

typedef int GpStatus;
typedef struct {
  UINT32 GdiplusVersion;
  void *DebugEventCallback;
  BOOL SuppressBackgroundThread;
  BOOL SuppressExternalCodecs;
} GpStartupInput;
typedef struct {
  float x, y;
} GpPointF;

static struct {
  HMODULE dll;
  ULONG_PTR token;
  int ok;
  GpStatus(WINAPI *Startup)(ULONG_PTR *, const GpStartupInput *, void *);
  void(WINAPI *Shutdown)(ULONG_PTR);
  GpStatus(WINAPI *CreateFromHDC)(HDC, void **);
  GpStatus(WINAPI *DeleteGraphics)(void *);
  GpStatus(WINAPI *SetSmoothingMode)(void *, int);
  GpStatus(WINAPI *SetInterpolationMode)(void *, int);
  GpStatus(WINAPI *SetPixelOffsetMode)(void *, int);
  GpStatus(WINAPI *CreateSolidFill)(DWORD, void **);
  GpStatus(WINAPI *DeleteBrush)(void *);
  GpStatus(WINAPI *CreatePen1)(DWORD, float, int, void **);
  GpStatus(WINAPI *DeletePen)(void *);
  GpStatus(WINAPI *SetPenLineCap)(void *, int, int, int);
  GpStatus(WINAPI *SetPenLineJoin)(void *, int);
  GpStatus(WINAPI *CreatePath)(int, void **);
  GpStatus(WINAPI *DeletePath)(void *);
  GpStatus(WINAPI *AddPathArc)(void *, float, float, float, float, float, float);
  GpStatus(WINAPI *ClosePathFigure)(void *);
  GpStatus(WINAPI *FillPath)(void *, void *, void *);
  GpStatus(WINAPI *DrawPath)(void *, void *, void *);
  GpStatus(WINAPI *FillEllipse)(void *, void *, float, float, float, float);
  GpStatus(WINAPI *DrawEllipse)(void *, void *, float, float, float, float);
  GpStatus(WINAPI *DrawLines)(void *, void *, const GpPointF *, int);
  GpStatus(WINAPI *CreateLineBrushI)(const POINT *, const POINT *, DWORD, DWORD, int, void **);
  GpStatus(WINAPI *SetClipPath)(void *, void *, int);
  GpStatus(WINAPI *LoadBitmap)(const WCHAR *, void **);
  GpStatus(WINAPI *DisposeImage)(void *);
  GpStatus(WINAPI *DrawImageRect)(void *, void *, float, float, float, float);
} gp;

#define GP_LOAD(field, name) gp.field = (void *)GetProcAddress(gp.dll, name)

static void gp_start(void) {
  GpStartupInput in;
  if (gp.dll) return;
  gp.dll = LoadLibraryW(L"gdiplus.dll");
  if (!gp.dll) return;
  GP_LOAD(Startup, "GdiplusStartup");
  GP_LOAD(Shutdown, "GdiplusShutdown");
  GP_LOAD(CreateFromHDC, "GdipCreateFromHDC");
  GP_LOAD(DeleteGraphics, "GdipDeleteGraphics");
  GP_LOAD(SetSmoothingMode, "GdipSetSmoothingMode");
  GP_LOAD(SetInterpolationMode, "GdipSetInterpolationMode");
  GP_LOAD(SetPixelOffsetMode, "GdipSetPixelOffsetMode");
  GP_LOAD(CreateSolidFill, "GdipCreateSolidFill");
  GP_LOAD(DeleteBrush, "GdipDeleteBrush");
  GP_LOAD(CreatePen1, "GdipCreatePen1");
  GP_LOAD(DeletePen, "GdipDeletePen");
  GP_LOAD(SetPenLineCap, "GdipSetPenLineCap197819");
  GP_LOAD(SetPenLineJoin, "GdipSetPenLineJoin");
  GP_LOAD(CreatePath, "GdipCreatePath");
  GP_LOAD(DeletePath, "GdipDeletePath");
  GP_LOAD(AddPathArc, "GdipAddPathArc");
  GP_LOAD(ClosePathFigure, "GdipClosePathFigure");
  GP_LOAD(FillPath, "GdipFillPath");
  GP_LOAD(DrawPath, "GdipDrawPath");
  GP_LOAD(FillEllipse, "GdipFillEllipse");
  GP_LOAD(DrawEllipse, "GdipDrawEllipse");
  GP_LOAD(DrawLines, "GdipDrawLines");
  GP_LOAD(CreateLineBrushI, "GdipCreateLineBrushI");
  GP_LOAD(SetClipPath, "GdipSetClipPath");
  GP_LOAD(LoadBitmap, "GdipCreateBitmapFromFile");
  GP_LOAD(DisposeImage, "GdipDisposeImage");
  GP_LOAD(DrawImageRect, "GdipDrawImageRect");
  if (!gp.Startup || !gp.CreateFromHDC || !gp.FillPath || !gp.DrawPath || !gp.CreatePath || !gp.AddPathArc || !gp.CreateSolidFill || !gp.CreatePen1) return;
  memset(&in, 0, sizeof in);
  in.GdiplusVersion = 1;
  if (gp.Startup(&gp.token, &in, NULL) == 0) gp.ok = 1;
}
static void gp_stop(void) {
  if (gp.ok && gp.Shutdown) gp.Shutdown(gp.token);
  gp.ok = 0;
  if (gp.dll) FreeLibrary(gp.dll);
  gp.dll = NULL;
}

/* a graphics context on a device context, with the quality settings the shapes want */
static void *gp_graphics(HDC dc) {
  void *g = NULL;
  if (!gp.ok || gp.CreateFromHDC(dc, &g) != 0) return NULL;
  gp.SetSmoothingMode(g, 4);      /* anti-alias */
  gp.SetPixelOffsetMode(g, 2);    /* high quality */
  gp.SetInterpolationMode(g, 7);  /* high quality bicubic */
  return g;
}
/* a rounded rectangle as a path: x y w h and the corner radius, in pixels */
static void *gp_round_path(float x, float y, float w, float h, float r) {
  void *p = NULL;
  float d;
  if (gp.CreatePath(0, &p) != 0) return NULL;
  if (r < 0.5f) r = 0.5f;
  if (r * 2 > h) r = h / 2;
  if (r * 2 > w) r = w / 2;
  d = r * 2;
  gp.AddPathArc(p, x, y, d, d, 180, 90);
  gp.AddPathArc(p, x + w - d, y, d, d, 270, 90);
  gp.AddPathArc(p, x + w - d, y + h - d, d, d, 0, 90);
  gp.AddPathArc(p, x, y + h - d, d, d, 90, 90);
  gp.ClosePathFigure(p);
  return p;
}

/* a filled and outlined rounded rectangle (fill / line may be CLR_NONE) */
static void shape_round(HDC dc, const RECT *rc, int radius, COLORREF fill, COLORREF line, int alpha_fill) {
  void *g = gp_graphics(dc);
  float x = (float)rc->left + 0.5f, y = (float)rc->top + 0.5f, w = (float)(rc->right - rc->left) - 1.0f, h = (float)(rc->bottom - rc->top) - 1.0f;
  if (g) {
    void *path = gp_round_path(x, y, w, h, (float)radius);
    if (path) {
      if (fill != CLR_NONE) {
        void *br = NULL;
        if (gp.CreateSolidFill(ARGB(fill, alpha_fill), &br) == 0) {
          gp.FillPath(g, br, path);
          gp.DeleteBrush(br);
        }
      }
      if (line != CLR_NONE) {
        void *pen = NULL;
        if (gp.CreatePen1(ARGB(line, 255), 1.0f, 2, &pen) == 0) {
          gp.DrawPath(g, pen, path);
          gp.DeletePen(pen);
        }
      }
      gp.DeletePath(path);
    }
    gp.DeleteGraphics(g);
  } else {
    HPEN pen = CreatePen(PS_SOLID, 1, line == CLR_NONE ? fill : line);
    HBRUSH br = fill == CLR_NONE ? (HBRUSH)GetStockObject(NULL_BRUSH) : CreateSolidBrush(fill);
    HGDIOBJ op = SelectObject(dc, pen), ob = SelectObject(dc, br);
    RoundRect(dc, rc->left, rc->top, rc->right, rc->bottom, radius * 2, radius * 2);
    SelectObject(dc, op);
    SelectObject(dc, ob);
    DeleteObject(pen);
    if (fill != CLR_NONE) DeleteObject(br);
  }
}
/* a vertical gradient-filled rounded rectangle (the primary button, the progress bar) */
static void shape_round_gradient(HDC dc, const RECT *rc, int radius, COLORREF top, COLORREF bottom, COLORREF line, int horizontal) {
  void *g = gp_graphics(dc);
  if (!g) {
    shape_round(dc, rc, radius, top, line, 255);
    return;
  }
  {
    float x = (float)rc->left + 0.5f, y = (float)rc->top + 0.5f, w = (float)(rc->right - rc->left) - 1.0f, h = (float)(rc->bottom - rc->top) - 1.0f;
    void *path = gp_round_path(x, y, w, h, (float)radius);
    POINT a, b;
    void *br = NULL;
    if (horizontal) {
      a.x = rc->left;
      a.y = rc->top;
      b.x = rc->right;
      b.y = rc->top;
    } else {
      a.x = rc->left;
      a.y = rc->top;
      b.x = rc->left;
      b.y = rc->bottom;
    }
    if (path && gp.CreateLineBrushI(&a, &b, ARGB(top, 255), ARGB(bottom, 255), 0, &br) == 0) {
      gp.FillPath(g, br, path);
      gp.DeleteBrush(br);
    }
    if (path && line != CLR_NONE) {
      void *pen = NULL;
      if (gp.CreatePen1(ARGB(line, 255), 1.0f, 2, &pen) == 0) {
        gp.DrawPath(g, pen, path);
        gp.DeletePen(pen);
      }
    }
    if (path) gp.DeletePath(path);
  }
  gp.DeleteGraphics(g);
}
static void shape_circle(HDC dc, const RECT *rc, COLORREF fill, COLORREF line) {
  void *g = gp_graphics(dc);
  float x = (float)rc->left + 0.5f, y = (float)rc->top + 0.5f, w = (float)(rc->right - rc->left) - 1.0f, h = (float)(rc->bottom - rc->top) - 1.0f;
  if (g) {
    void *br = NULL, *pen = NULL;
    if (fill != CLR_NONE && gp.CreateSolidFill(ARGB(fill, 255), &br) == 0) {
      gp.FillEllipse(g, br, x, y, w, h);
      gp.DeleteBrush(br);
    }
    if (line != CLR_NONE && gp.CreatePen1(ARGB(line, 255), 1.0f, 2, &pen) == 0) {
      gp.DrawEllipse(g, pen, x, y, w, h);
      gp.DeletePen(pen);
    }
    gp.DeleteGraphics(g);
  } else {
    HPEN pen = CreatePen(PS_SOLID, 1, line == CLR_NONE ? fill : line);
    HBRUSH br = fill == CLR_NONE ? (HBRUSH)GetStockObject(NULL_BRUSH) : CreateSolidBrush(fill);
    HGDIOBJ op = SelectObject(dc, pen), ob = SelectObject(dc, br);
    Ellipse(dc, rc->left, rc->top, rc->right, rc->bottom);
    SelectObject(dc, op);
    SelectObject(dc, ob);
    DeleteObject(pen);
    if (fill != CLR_NONE) DeleteObject(br);
  }
}
/* a poly-line with round ends: check marks and chevrons */
static void stroke_lines(HDC dc, const GpPointF *pts, int n, COLORREF color, float width) {
  void *g = gp_graphics(dc);
  if (g) {
    void *pen = NULL;
    if (gp.CreatePen1(ARGB(color, 255), width, 2, &pen) == 0) {
      gp.SetPenLineCap(pen, 2, 2, 2);
      if (gp.SetPenLineJoin) gp.SetPenLineJoin(pen, 2);
      gp.DrawLines(g, pen, pts, n);
      gp.DeletePen(pen);
    }
    gp.DeleteGraphics(g);
  } else {
    HPEN pen = CreatePen(PS_SOLID, (int)(width + 0.5f), color);
    HGDIOBJ op = SelectObject(dc, pen);
    int i;
    MoveToEx(dc, (int)pts[0].x, (int)pts[0].y, NULL);
    for (i = 1; i < n; i++) LineTo(dc, (int)pts[i].x, (int)pts[i].y);
    SelectObject(dc, op);
    DeleteObject(pen);
  }
}

/* ------------------------------------------------------------------------------------------------------------------ */
/* small helpers                                                                                                      */
/* ------------------------------------------------------------------------------------------------------------------ */

static void make_font(int style, int points, int weight, BOOL underline) {
  HFONT f = CreateFontW(-MulDiv(points * 10, g_dpi, 720), 0, 0, 0, weight, FALSE, underline, FALSE, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, DEFAULT_PITCH | FF_DONTCARE, L"Segoe UI");
  if (style >= 0) g_font[style] = f;
}
static HFONT make_font_pt(int tenths, int weight, BOOL underline) {
  return CreateFontW(-MulDiv(tenths, g_dpi, 720), 0, 0, 0, weight, FALSE, underline, FALSE, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, DEFAULT_PITCH | FF_DONTCARE, L"Segoe UI");
}
static void create_resources(void) {
  g_font[ST_DEFAULT] = make_font_pt(90, FW_NORMAL, FALSE);
  g_font[ST_BODY] = make_font_pt(90, FW_NORMAL, FALSE);
  g_font[ST_MUTED] = make_font_pt(90, FW_NORMAL, FALSE);
  g_font[ST_FAINT] = make_font_pt(85, FW_NORMAL, FALSE);
  g_font[ST_ACCENT] = make_font_pt(90, FW_SEMIBOLD, FALSE);
  g_font[ST_LINK] = make_font_pt(100, FW_NORMAL, FALSE);
  g_font[ST_BRAND] = make_font_pt(80, FW_NORMAL, FALSE);
  g_font[ST_TITLE] = make_font_pt(200, FW_SEMIBOLD, FALSE);
  g_font[ST_LEAD] = make_font_pt(110, FW_SEMIBOLD, FALSE);
  g_font[ST_HEAD_TITLE] = make_font_pt(105, FW_SEMIBOLD, FALSE);
  g_font[ST_HEAD_SUB] = make_font_pt(90, FW_NORMAL, FALSE);
  g_font[ST_COUNTER] = make_font_pt(85, FW_NORMAL, FALSE);
  g_font[ST_CAP_TITLE] = make_font_pt(105, FW_SEMIBOLD, FALSE);
  g_font[ST_CAP] = make_font_pt(95, FW_NORMAL, FALSE);
  g_font[ST_DESC] = make_font_pt(105, FW_NORMAL, FALSE);
  g_fontLinkHover = make_font_pt(100, FW_NORMAL, TRUE);
  g_fontButton = make_font_pt(90, FW_SEMIBOLD, FALSE);
  g_brBg = CreateSolidBrush(C_BG);
  g_brFooter = CreateSolidBrush(C_FOOTER);
  g_brSurface = CreateSolidBrush(C_SURFACE);
}
static void free_resources(void) {
  int i;
  for (i = 0; i < ST_COUNT; i++)
    if (g_font[i]) DeleteObject(g_font[i]);
  memset(g_font, 0, sizeof g_font);
  if (g_fontLinkHover) DeleteObject(g_fontLinkHover);
  if (g_fontButton) DeleteObject(g_fontButton);
  g_fontLinkHover = g_fontButton = NULL;
  if (g_brBg) DeleteObject(g_brBg);
  if (g_brFooter) DeleteObject(g_brFooter);
  if (g_brSurface) DeleteObject(g_brSurface);
  g_brBg = g_brFooter = g_brSurface = NULL;
}
static COLORREF style_color(int style) {
  switch (style) {
    case ST_MUTED:
    case ST_HEAD_SUB:
    case ST_CAP:
    case ST_DESC:
      return C_TEXT2;
    case ST_FAINT:
    case ST_BRAND:
    case ST_COUNTER:
      return C_TEXT3;
    case ST_ACCENT:
    case ST_LINK:
      return C_ACCENT_T;
    default:
      return C_TEXT;
  }
}
static int get_dpi(HWND hwnd) {
  typedef UINT(WINAPI * GetDpiForWindowFn)(HWND);
  GetDpiForWindowFn fn = (GetDpiForWindowFn)GetProcAddress(GetModuleHandleW(L"user32.dll"), "GetDpiForWindow");
  int dpi = 0;
  if (fn && hwnd) dpi = (int)fn(hwnd);
  if (dpi <= 0) {
    HDC dc = GetDC(NULL);
    dpi = GetDeviceCaps(dc, LOGPIXELSX);
    ReleaseDC(NULL, dc);
  }
  return dpi > 0 ? dpi : 96;
}
static LONG_PTR old_proc(HWND hwnd) { return (LONG_PTR)GetPropW(hwnd, PROP_OLD); }
static int is_class(HWND hwnd, const wchar_t *name) {
  wchar_t cls[64];
  if (!GetClassNameW(hwnd, cls, 64)) return 0;
  return _wcsicmp(cls, name) == 0;
}
static int ctl_id(HWND hwnd) { return (int)GetWindowLongPtrW(hwnd, GWLP_ID); }
/* the colour behind a control: the footer band for what sits in the footer, the page colour for the rest */
static COLORREF backdrop_for(HWND hwnd) {
  if (g_main && GetParent(hwnd) == g_main) {
    RECT r, m;
    GetWindowRect(hwnd, &r);
    GetWindowRect(g_main, &m);
    if (g_footerH > 0 && (r.top - m.top) >= 0) {
      RECT c;
      GetClientRect(g_main, &c);
      POINT p = {0, 0};
      ClientToScreen(g_main, &p);
      if (r.top - p.y >= c.bottom - g_footerH) return C_FOOTER;
    }
  }
  return C_BG;
}

/* ------------------------------------------------------------------------------------------------------------------ */
/* buttons                                                                                                            */
/* ------------------------------------------------------------------------------------------------------------------ */

static void draw_text(HDC dc, const wchar_t *text, RECT *rc, UINT flags, HFONT font, COLORREF color) {
  HGDIOBJ of = SelectObject(dc, font);
  SetBkMode(dc, TRANSPARENT);
  SetTextColor(dc, color);
  DrawTextW(dc, text, -1, rc, flags);
  SelectObject(dc, of);
}

/* "< &Back" -> "&Back", "&Next >" -> "&Next": the arrows of the stock language files are dropped */
static void clean_button_text(wchar_t *t) {
  size_t n = wcslen(t);
  if (n > 2 && t[0] == L'<' && t[1] == L' ') memmove(t, t + 2, (n - 1) * sizeof(wchar_t));
  n = wcslen(t);
  if (n > 2 && t[n - 1] == L'>' && t[n - 2] == L' ') t[n - 2] = 0;
}

static void paint_push(HWND hwnd, HDC dc, RECT rc, COLORREF back) {
  int role = (int)(INT_PTR)GetPropW(hwnd, PROP_ROLE);
  int hover = GetPropW(hwnd, PROP_HOVER) != NULL;
  LRESULT st = SendMessageW(hwnd, BM_GETSTATE, 0, 0);
  int pushed = (st & BST_PUSHED) != 0, focus = (st & BST_FOCUS) != 0;
  int enabled = IsWindowEnabled(hwnd);
  wchar_t text[256];
  RECT tr = rc;
  COLORREF tc = C_TEXT;
  int radius = S(8);
  FillRect(dc, &rc, back == C_FOOTER ? g_brFooter : g_brBg);
  GetWindowTextW(hwnd, text, 256);
  clean_button_text(text);
  if (role == ROLE_AUTO) role = ROLE_SECONDARY;
  if (role == ROLE_PREV || role == ROLE_NEXT) {
    RECT cr = rc;
    int d = min(rc.right - rc.left, rc.bottom - rc.top), cx, cy;
    GpPointF pts[3];
    float u = (float)d;
    cr.left = (rc.left + rc.right - d) / 2;
    cr.top = (rc.top + rc.bottom - d) / 2;
    cr.right = cr.left + d;
    cr.bottom = cr.top + d;
    cx = cr.left;
    cy = cr.top;
    shape_circle(dc, &cr, !enabled ? C_BG : pushed ? C_SURFACE3 : hover ? C_SURFACE2 : C_SURFACE, focus ? C_ACCENT_T : hover ? C_ACCENT_T : C_LINE2);
    if (role == ROLE_PREV) {
      pts[0].x = cx + u * 0.57f; pts[0].y = cy + u * 0.30f;
      pts[1].x = cx + u * 0.40f; pts[1].y = cy + u * 0.50f;
      pts[2].x = cx + u * 0.57f; pts[2].y = cy + u * 0.70f;
    } else {
      pts[0].x = cx + u * 0.43f; pts[0].y = cy + u * 0.30f;
      pts[1].x = cx + u * 0.60f; pts[1].y = cy + u * 0.50f;
      pts[2].x = cx + u * 0.43f; pts[2].y = cy + u * 0.70f;
    }
    stroke_lines(dc, pts, 3, enabled ? C_TEXT : C_TEXT3, (float)S(2));
    return;
  }
  if (role == ROLE_PRIMARY) {
    COLORREF top = pushed ? C_ACCENT_D : hover ? C_ACCENT_H : C_ACCENT, bottom = pushed ? C_ACCENT_D : hover ? C_ACCENT : C_ACCENT_D;
    if (!enabled) {
      shape_round(dc, &rc, radius, C_SURFACE, C_LINE, 255);
      tc = C_TEXT3;
    } else {
      shape_round_gradient(dc, &rc, radius, top, bottom, focus ? C_ACCENT_T : CLR_NONE, 0);
      tc = RGB(255, 255, 255);
    }
  } else {
    COLORREF fill = !enabled ? back : pushed ? C_SURFACE3 : hover ? C_SURFACE2 : C_SURFACE;
    shape_round(dc, &rc, radius, fill, !enabled ? C_LINE : focus ? C_ACCENT_T : hover ? C_LINE2 : C_LINE2, 255);
    tc = enabled ? C_TEXT : C_TEXT3;
  }
  if (pushed) OffsetRect(&tr, 0, 1);
  draw_text(dc, text, &tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE, g_fontButton, tc);
}

static void paint_check(HWND hwnd, HDC dc, RECT rc, COLORREF back, int radio) {
  int hover = GetPropW(hwnd, PROP_HOVER) != NULL;
  LRESULT st = SendMessageW(hwnd, BM_GETSTATE, 0, 0);
  int checked = (st & 3) == BST_CHECKED || (st & 3) == BST_INDETERMINATE;
  int focus = (st & BST_FOCUS) != 0, pushed = (st & BST_PUSHED) != 0;
  int enabled = IsWindowEnabled(hwnd);
  int box = S(18);
  RECT br, tr = rc;
  wchar_t text[256];
  COLORREF border, fill;
  FillRect(dc, &rc, back == C_FOOTER ? g_brFooter : g_brBg);
  br.left = rc.left + S(1);
  br.top = (rc.top + rc.bottom - box) / 2;
  br.right = br.left + box;
  br.bottom = br.top + box;
  border = !enabled ? C_LINE : checked ? C_ACCENT : (hover || focus) ? C_ACCENT_T : C_LINE2;
  fill = !enabled ? C_BG : checked ? (pushed ? C_ACCENT_D : hover ? C_ACCENT_H : C_ACCENT) : pushed ? C_SURFACE3 : hover ? C_SURFACE2 : C_SURFACE;
  if (radio) {
    shape_circle(dc, &br, fill, border);
    if (checked) {
      RECT dot = br;
      InflateRect(&dot, -S(5), -S(5));
      shape_circle(dc, &dot, RGB(255, 255, 255), CLR_NONE);
    }
  } else {
    shape_round(dc, &br, S(5), fill, border, 255);
    if (checked) {
      GpPointF p[3];
      float u = (float)box;
      p[0].x = br.left + u * 0.26f; p[0].y = br.top + u * 0.53f;
      p[1].x = br.left + u * 0.43f; p[1].y = br.top + u * 0.70f;
      p[2].x = br.left + u * 0.75f; p[2].y = br.top + u * 0.32f;
      stroke_lines(dc, p, 3, RGB(255, 255, 255), (float)S(2));
    }
  }
  tr.left = br.right + S(10);
  GetWindowTextW(hwnd, text, 256);
  draw_text(dc, text, &tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS, g_font[ST_BODY], enabled ? C_TEXT : C_TEXT3);
}

static void paint_group(HWND hwnd, HDC dc, RECT rc, COLORREF back) {
  wchar_t text[256];
  RECT frame = rc, label;
  SIZE sz = {0, 0};
  int enabled = IsWindowEnabled(hwnd);
  FillRect(dc, &rc, g_brBg);
  GetWindowTextW(hwnd, text, 256);
  if (text[0]) {
    HGDIOBJ of = SelectObject(dc, g_font[ST_MUTED]);
    GetTextExtentPoint32W(dc, text, (int)wcslen(text), &sz);
    SelectObject(dc, of);
  }
  frame.top += sz.cy / 2;
  shape_round(dc, &frame, S(9), CLR_NONE, C_LINE2, 255);
  if (text[0]) {
    label.left = rc.left + S(14);
    label.top = rc.top;
    label.right = label.left + sz.cx + S(12);
    label.bottom = rc.top + sz.cy;
    FillRect(dc, &label, g_brBg);
    label.left += S(6);
    draw_text(dc, text, &label, DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX, g_font[ST_MUTED], enabled ? C_TEXT2 : C_TEXT3);
  }
  (void)back;
}

static void paint_button_window(HWND hwnd, HDC hdc) {
  RECT rc;
  HDC mdc;
  HBITMAP bmp, ob;
  int w, h;
  DWORD style = (DWORD)GetWindowLongW(hwnd, GWL_STYLE);
  int type = style & BS_TYPEMASK;
  COLORREF back = backdrop_for(hwnd);
  GetClientRect(hwnd, &rc);
  w = rc.right;
  h = rc.bottom;
  if (w <= 0 || h <= 0) return;
  mdc = CreateCompatibleDC(hdc);
  bmp = CreateCompatibleBitmap(hdc, w, h);
  ob = (HBITMAP)SelectObject(mdc, bmp);
  if (type == BS_GROUPBOX)
    paint_group(hwnd, mdc, rc, back);
  else if (type == BS_CHECKBOX || type == BS_AUTOCHECKBOX || type == BS_3STATE || type == BS_AUTO3STATE)
    paint_check(hwnd, mdc, rc, back, 0);
  else if (type == BS_RADIOBUTTON || type == BS_AUTORADIOBUTTON)
    paint_check(hwnd, mdc, rc, back, 1);
  else
    paint_push(hwnd, mdc, rc, back);
  BitBlt(hdc, 0, 0, w, h, mdc, 0, 0, SRCCOPY);
  SelectObject(mdc, ob);
  DeleteObject(bmp);
  DeleteDC(mdc);
}

static LRESULT CALLBACK ButtonProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
  WNDPROC old = (WNDPROC)old_proc(hwnd);
  switch (msg) {
    case WM_PAINT: {
      PAINTSTRUCT ps;
      HDC dc = BeginPaint(hwnd, &ps);
      paint_button_window(hwnd, dc);
      EndPaint(hwnd, &ps);
      return 0;
    }
    case WM_PRINTCLIENT:
      paint_button_window(hwnd, (HDC)wp);
      return 0;
    case WM_ERASEBKGND:
      return 1;
    case WM_MOUSEMOVE:
      if (!GetPropW(hwnd, PROP_HOVER)) {
        TRACKMOUSEEVENT t;
        SetPropW(hwnd, PROP_HOVER, (HANDLE)1);
        t.cbSize = sizeof t;
        t.dwFlags = TME_LEAVE;
        t.hwndTrack = hwnd;
        t.dwHoverTime = 0;
        TrackMouseEvent(&t);
        InvalidateRect(hwnd, NULL, FALSE);
      }
      break;
    case WM_MOUSELEAVE:
      RemovePropW(hwnd, PROP_HOVER);
      InvalidateRect(hwnd, NULL, FALSE);
      break;
    case WM_NCDESTROY:
      SetWindowLongPtrW(hwnd, GWLP_WNDPROC, (LONG_PTR)old);
      RemovePropW(hwnd, PROP_OLD);
      RemovePropW(hwnd, PROP_ROLE);
      RemovePropW(hwnd, PROP_HOVER);
      RemovePropW(hwnd, PROP_DONE);
      break;
    case WM_SETFOCUS:
    case WM_KILLFOCUS:
    case WM_ENABLE:
    case WM_SETTEXT:
    case BM_SETCHECK:
    case BM_SETSTATE:
    case BM_SETSTYLE: {
      LRESULT r = CallWindowProcW(old, hwnd, msg, wp, lp);
      InvalidateRect(hwnd, NULL, FALSE);
      return r;
    }
    default:
      break;
  }
  return CallWindowProcW(old, hwnd, msg, wp, lp);
}

/* ------------------------------------------------------------------------------------------------------------------ */
/* progress bar, edit box, labels that act as links                                                                   */
/* ------------------------------------------------------------------------------------------------------------------ */

static LRESULT CALLBACK ProgressProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
  WNDPROC old = (WNDPROC)old_proc(hwnd);
  switch (msg) {
    case WM_PAINT:
    case WM_PRINTCLIENT: {
      PAINTSTRUCT ps;
      HDC dc = msg == WM_PAINT ? BeginPaint(hwnd, &ps) : (HDC)wp, mdc;
      RECT rc, bar, fill;
      HBITMAP bmp, ob;
      int lo = (int)SendMessageW(hwnd, PBM_GETRANGE, TRUE, 0), hi = (int)SendMessageW(hwnd, PBM_GETRANGE, FALSE, 0), pos = (int)SendMessageW(hwnd, PBM_GETPOS, 0, 0);
      int bh = S(8), w, h;
      GetClientRect(hwnd, &rc);
      w = rc.right;
      h = rc.bottom;
      mdc = CreateCompatibleDC(dc);
      bmp = CreateCompatibleBitmap(dc, w, h);
      ob = (HBITMAP)SelectObject(mdc, bmp);
      FillRect(mdc, &rc, g_brBg);
      bar = rc;
      bar.top = (rc.top + rc.bottom - bh) / 2;
      bar.bottom = bar.top + bh;
      shape_round(mdc, &bar, bh / 2, C_SURFACE2, C_LINE, 255);
      if (hi > lo && pos > lo) {
        fill = bar;
        fill.right = bar.left + (int)(((double)(bar.right - bar.left)) * (double)(pos - lo) / (double)(hi - lo));
        if (fill.right - fill.left < bh) fill.right = fill.left + bh;
        shape_round_gradient(mdc, &fill, bh / 2, C_ACCENT, C_ACCENT_T, CLR_NONE, 1);
      }
      BitBlt(dc, 0, 0, w, h, mdc, 0, 0, SRCCOPY);
      SelectObject(mdc, ob);
      DeleteObject(bmp);
      DeleteDC(mdc);
      if (msg == WM_PAINT) EndPaint(hwnd, &ps);
      return 0;
    }
    case WM_ERASEBKGND:
      return 1;
    case PBM_SETPOS:
    case PBM_SETRANGE:
    case PBM_SETRANGE32:
    case PBM_DELTAPOS: {
      LRESULT r = CallWindowProcW(old, hwnd, msg, wp, lp);
      InvalidateRect(hwnd, NULL, FALSE);
      return r;
    }
    case WM_NCDESTROY:
      SetWindowLongPtrW(hwnd, GWLP_WNDPROC, (LONG_PTR)old);
      RemovePropW(hwnd, PROP_OLD);
      RemovePropW(hwnd, PROP_DONE);
      break;
    default:
      break;
  }
  return CallWindowProcW(old, hwnd, msg, wp, lp);
}

static LRESULT CALLBACK EditProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
  WNDPROC old = (WNDPROC)old_proc(hwnd);
  switch (msg) {
    case WM_NCCALCSIZE: {
      /* a single line of text sits at the top of an edit that is taller than the line: shrink the client area to the
       * text so that the margin above and below is the same */
      LRESULT res = CallWindowProcW(old, hwnd, msg, wp, lp);
      if (wp && !(GetWindowLongW(hwnd, GWL_STYLE) & ES_MULTILINE)) {
        NCCALCSIZE_PARAMS *p = (NCCALCSIZE_PARAMS *)lp;
        HDC dc = GetDC(hwnd);
        HFONT f = (HFONT)SendMessageW(hwnd, WM_GETFONT, 0, 0), of = NULL;
        TEXTMETRICW tm;
        int pad;
        if (f) of = (HFONT)SelectObject(dc, f);
        GetTextMetricsW(dc, &tm);
        if (of) SelectObject(dc, of);
        ReleaseDC(hwnd, dc);
        pad = ((p->rgrc[0].bottom - p->rgrc[0].top) - tm.tmHeight) / 2;
        if (pad > 0) {
          p->rgrc[0].top += pad;
          p->rgrc[0].bottom -= pad;
        }
      }
      return res;
    }
    case WM_NCPAINT: {
      HDC dc = GetWindowDC(hwnd);
      RECT r, c, cl;
      POINT org = {0, 0};
      HBRUSH b = CreateSolidBrush(GetFocus() == hwnd ? C_ACCENT_T : C_LINE2);
      LRESULT res = CallWindowProcW(old, hwnd, msg, wp, lp); /* scroll bars, if any */
      GetWindowRect(hwnd, &r);
      /* the bands above and below the text (see WM_NCCALCSIZE) are the edit's own colour */
      GetClientRect(hwnd, &cl);
      ClientToScreen(hwnd, &org);
      OffsetRect(&cl, org.x - r.left, org.y - r.top);
      OffsetRect(&r, -r.left, -r.top);
      {
        HBRUSH fill = CreateSolidBrush(C_SURFACE);
        int saved = SaveDC(dc);
        ExcludeClipRect(dc, cl.left, cl.top, cl.right, cl.bottom);
        FillRect(dc, &r, fill);
        RestoreDC(dc, saved);
        DeleteObject(fill);
      }
      FrameRect(dc, &r, b);
      c = r;
      InflateRect(&c, -1, -1);
      DeleteObject(b);
      b = CreateSolidBrush(C_SURFACE);
      FrameRect(dc, &c, b);
      DeleteObject(b);
      ReleaseDC(hwnd, dc);
      return res;
    }
    case WM_SETFOCUS:
    case WM_KILLFOCUS: {
      LRESULT r = CallWindowProcW(old, hwnd, msg, wp, lp);
      SetWindowPos(hwnd, NULL, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
      return r;
    }
    case WM_NCDESTROY:
      SetWindowLongPtrW(hwnd, GWLP_WNDPROC, (LONG_PTR)old);
      RemovePropW(hwnd, PROP_OLD);
      RemovePropW(hwnd, PROP_DONE);
      break;
    default:
      break;
  }
  return CallWindowProcW(old, hwnd, msg, wp, lp);
}

/* a label that is a link: hand cursor, underline under the pointer */
static LRESULT CALLBACK LinkProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
  WNDPROC old = (WNDPROC)old_proc(hwnd);
  switch (msg) {
    case WM_SETCURSOR:
      SetCursor(LoadCursor(NULL, IDC_HAND));
      return TRUE;
    case WM_MOUSEMOVE:
      if (!GetPropW(hwnd, PROP_HOVER)) {
        TRACKMOUSEEVENT t;
        SetPropW(hwnd, PROP_HOVER, (HANDLE)1);
        t.cbSize = sizeof t;
        t.dwFlags = TME_LEAVE;
        t.hwndTrack = hwnd;
        t.dwHoverTime = 0;
        TrackMouseEvent(&t);
        SendMessageW(hwnd, WM_SETFONT, (WPARAM)g_fontLinkHover, TRUE);
      }
      break;
    case WM_MOUSELEAVE:
      RemovePropW(hwnd, PROP_HOVER);
      SendMessageW(hwnd, WM_SETFONT, (WPARAM)g_font[ST_LINK], TRUE);
      break;
    case WM_NCDESTROY:
      SetWindowLongPtrW(hwnd, GWLP_WNDPROC, (LONG_PTR)old);
      RemovePropW(hwnd, PROP_OLD);
      RemovePropW(hwnd, PROP_HOVER);
      RemovePropW(hwnd, PROP_STYLE);
      RemovePropW(hwnd, PROP_DONE);
      break;
    default:
      break;
  }
  return CallWindowProcW(old, hwnd, msg, wp, lp);
}

/* a link that nsDialogs made as an owner-drawn button (the finish page's "Read the guide"): painted here, in the accent
 * colour and underlined under the pointer; clicks still reach nsDialogs as BN_CLICKED */
static LRESULT CALLBACK LinkButtonProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
  WNDPROC old = (WNDPROC)old_proc(hwnd);
  switch (msg) {
    case WM_ERASEBKGND:
      return 1;
    case WM_PAINT:
    case WM_PRINTCLIENT: {
      PAINTSTRUCT ps;
      HDC dc = msg == WM_PAINT ? BeginPaint(hwnd, &ps) : (HDC)wp;
      RECT rc;
      wchar_t text[256];
      int hover = GetPropW(hwnd, PROP_HOVER) != NULL;
      GetClientRect(hwnd, &rc);
      FillRect(dc, &rc, g_brBg);
      GetWindowTextW(hwnd, text, 256);
      SetBkMode(dc, TRANSPARENT);
      draw_text(dc, text, &rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, hover ? g_fontLinkHover : g_font[ST_LINK], hover ? C_ACCENT_H : C_ACCENT_T);
      if (msg == WM_PAINT) EndPaint(hwnd, &ps);
      return 0;
    }
    case WM_SETCURSOR:
      SetCursor(LoadCursor(NULL, IDC_HAND));
      return TRUE;
    case WM_MOUSEMOVE:
      if (!GetPropW(hwnd, PROP_HOVER)) {
        TRACKMOUSEEVENT t;
        SetPropW(hwnd, PROP_HOVER, (HANDLE)1);
        t.cbSize = sizeof t;
        t.dwFlags = TME_LEAVE;
        t.hwndTrack = hwnd;
        t.dwHoverTime = 0;
        TrackMouseEvent(&t);
        InvalidateRect(hwnd, NULL, FALSE);
      }
      break;
    case WM_MOUSELEAVE:
      RemovePropW(hwnd, PROP_HOVER);
      InvalidateRect(hwnd, NULL, FALSE);
      break;
    case WM_NCDESTROY:
      SetWindowLongPtrW(hwnd, GWLP_WNDPROC, (LONG_PTR)old);
      RemovePropW(hwnd, PROP_OLD);
      RemovePropW(hwnd, PROP_HOVER);
      RemovePropW(hwnd, PROP_STYLE);
      RemovePropW(hwnd, PROP_DONE);
      break;
    default:
      break;
  }
  return CallWindowProcW(old, hwnd, msg, wp, lp);
}

/* ------------------------------------------------------------------------------------------------------------------ */
/* windows that hold controls: the installer window and its pages                                                     */
/* ------------------------------------------------------------------------------------------------------------------ */

static void paint_main_background(HDC dc, const RECT *rc) {
  RECT r = *rc;
  HBRUSH line = CreateSolidBrush(C_LINE);
  FillRect(dc, rc, g_brBg);
  if (g_footerH > 0) {
    r.top = rc->bottom - g_footerH;
    FillRect(dc, &r, g_brFooter);
    r.bottom = r.top + 1;
    FillRect(dc, &r, line);
  }
  if (g_headerH > 0) {
    r = *rc;
    r.top = g_headerH - 1;
    r.bottom = g_headerH;
    FillRect(dc, &r, line);
  }
  DeleteObject(line);
}

static int style_of(HWND hwnd) { return (int)(INT_PTR)GetPropW(hwnd, PROP_STYLE); }

static LRESULT CALLBACK ParentProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
  WNDPROC old = (WNDPROC)old_proc(hwnd);
  switch (msg) {
    case WM_ERASEBKGND: {
      RECT rc;
      GetClientRect(hwnd, &rc);
      if (hwnd == g_main)
        paint_main_background((HDC)wp, &rc);
      else
        FillRect((HDC)wp, &rc, g_brBg);
      return 1;
    }
    case WM_CTLCOLORDLG:
      return (LRESULT)g_brBg;
    case WM_CTLCOLORSTATIC:
    case WM_CTLCOLORBTN: {
      HDC dc = (HDC)wp;
      HWND ctl = (HWND)lp;
      int st = style_of(ctl);
      int footer = (hwnd == g_main && ctl_id(ctl) == 1028);
      SetBkMode(dc, TRANSPARENT);
      SetBkColor(dc, footer ? C_FOOTER : C_BG);
      if (!IsWindowEnabled(ctl))
        SetTextColor(dc, C_TEXT3);
      else
        SetTextColor(dc, st ? style_color(st) : C_TEXT);
      return (LRESULT)(footer ? g_brFooter : g_brBg);
    }
    case WM_CTLCOLOREDIT:
    case WM_CTLCOLORLISTBOX: {
      HDC dc = (HDC)wp;
      SetBkColor(dc, C_SURFACE);
      SetTextColor(dc, C_TEXT);
      return (LRESULT)g_brSurface;
    }
    case WM_NCDESTROY:
      SetWindowLongPtrW(hwnd, GWLP_WNDPROC, (LONG_PTR)old);
      RemovePropW(hwnd, PROP_OLD);
      RemovePropW(hwnd, PROP_DONE);
      break;
    default:
      break;
  }
  return CallWindowProcW(old, hwnd, msg, wp, lp);
}

static void subclass(HWND hwnd, WNDPROC proc) {
  LONG_PTR old;
  if (GetPropW(hwnd, PROP_OLD)) return;
  old = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, (LONG_PTR)proc);
  SetPropW(hwnd, PROP_OLD, (HANDLE)old);
}

static BOOL CALLBACK skin_child(HWND hwnd, LPARAM lp) {
  wchar_t cls[64];
  DWORD style, ex;
  (void)lp;
  if (!GetClassNameW(hwnd, cls, 64)) return TRUE;
  style = (DWORD)GetWindowLongW(hwnd, GWL_STYLE);
  ex = (DWORD)GetWindowLongW(hwnd, GWL_EXSTYLE);
  if (GetPropW(hwnd, PROP_DONE)) return TRUE;
  if (_wcsicmp(cls, L"Button") == 0) {
    int type = style & BS_TYPEMASK;
    int id = ctl_id(hwnd);
    if (type == BS_OWNERDRAW || type == BS_USERBUTTON || type == BS_COMMANDLINK || type == BS_DEFCOMMANDLINK || type == BS_SPLITBUTTON || type == BS_DEFSPLITBUTTON) return TRUE;
    if (type == BS_GROUPBOX) SetWindowLongW(hwnd, GWL_STYLE, (LONG)(style | WS_CLIPSIBLINGS));
    subclass(hwnd, ButtonProc);
    if (type == BS_PUSHBUTTON || type == BS_DEFPUSHBUTTON) {
      if (!GetPropW(hwnd, PROP_ROLE)) SetPropW(hwnd, PROP_ROLE, (HANDLE)(INT_PTR)(GetParent(hwnd) == g_main && id == IDOK ? ROLE_PRIMARY : ROLE_SECONDARY));
    }
    SendMessageW(hwnd, WM_SETFONT, (WPARAM)g_font[ST_BODY], FALSE);
    SetPropW(hwnd, PROP_DONE, (HANDLE)1);
    InvalidateRect(hwnd, NULL, TRUE);
  } else if (_wcsicmp(cls, L"msctls_progress32") == 0) {
    subclass(hwnd, ProgressProc);
    SetPropW(hwnd, PROP_DONE, (HANDLE)1);
    InvalidateRect(hwnd, NULL, TRUE);
  } else if (_wcsicmp(cls, L"Edit") == 0) {
    SetWindowLongW(hwnd, GWL_EXSTYLE, (LONG)(ex & ~WS_EX_CLIENTEDGE));
    SetWindowLongW(hwnd, GWL_STYLE, (LONG)(style | WS_BORDER));
    subclass(hwnd, EditProc);
    SendMessageW(hwnd, WM_SETFONT, (WPARAM)g_font[ST_BODY], FALSE);
    SendMessageW(hwnd, EM_SETMARGINS, EC_LEFTMARGIN | EC_RIGHTMARGIN, MAKELONG(S(6), S(6)));
    SetWindowPos(hwnd, NULL, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    SetPropW(hwnd, PROP_DONE, (HANDLE)1);
  } else if (_wcsicmp(cls, L"SysListView32") == 0) {
    typedef HRESULT(WINAPI * SetThemeFn)(HWND, LPCWSTR, LPCWSTR);
    HMODULE ux = LoadLibraryW(L"uxtheme.dll");
    SetThemeFn fn = ux ? (SetThemeFn)GetProcAddress(ux, "SetWindowTheme") : NULL;
    if (fn) fn(hwnd, L"DarkMode_Explorer", NULL);
    SendMessageW(hwnd, LVM_SETBKCOLOR, 0, (LPARAM)C_SURFACE);
    SendMessageW(hwnd, LVM_SETTEXTBKCOLOR, 0, (LPARAM)C_SURFACE);
    SendMessageW(hwnd, LVM_SETTEXTCOLOR, 0, (LPARAM)C_TEXT2);
    SendMessageW(hwnd, WM_SETFONT, (WPARAM)g_font[ST_BODY], TRUE);
    SetWindowLongW(hwnd, GWL_EXSTYLE, (LONG)(ex & ~WS_EX_CLIENTEDGE));
    SetWindowLongW(hwnd, GWL_STYLE, (LONG)(style | WS_BORDER));
    SetWindowPos(hwnd, NULL, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    SetPropW(hwnd, PROP_DONE, (HANDLE)1);
  } else if (_wcsicmp(cls, L"Static") == 0) {
    int type = style & SS_TYPEMASK;
    if (type == SS_BITMAP || type == SS_ICON || type == SS_ENHMETAFILE || type == SS_OWNERDRAW) return TRUE;
    if (!GetPropW(hwnd, PROP_STYLE)) SendMessageW(hwnd, WM_SETFONT, (WPARAM)g_font[ST_BODY], FALSE);
    SetPropW(hwnd, PROP_DONE, (HANDLE)1);
  } else if (_wcsicmp(cls, L"#32770") == 0) {
    subclass(hwnd, ParentProc);
    SetPropW(hwnd, PROP_DONE, (HANDLE)1);
    InvalidateRect(hwnd, NULL, TRUE);
  } else if (_wcsicmp(cls, L"RichEdit20W") == 0 || _wcsicmp(cls, L"RICHEDIT50W") == 0) {
    SendMessageW(hwnd, (WM_USER + 67), 0, (LPARAM)C_SURFACE);
    SetPropW(hwnd, PROP_DONE, (HANDLE)1);
  }
  return TRUE;
}

static void skin_tree(HWND root) {
  if (!root) return;
  EnumChildWindows(root, skin_child, 0);
}

static void dark_title_bar(HWND hwnd) {
  typedef HRESULT(WINAPI * DwmSetFn)(HWND, DWORD, LPCVOID, DWORD);
  HMODULE dwm = LoadLibraryW(L"dwmapi.dll");
  DwmSetFn fn = dwm ? (DwmSetFn)GetProcAddress(dwm, "DwmSetWindowAttribute") : NULL;
  BOOL on = TRUE;
  COLORREF caption = C_BG, text = C_TEXT, border = C_LINE;
  if (!fn) return;
  if (fn(hwnd, 20, &on, sizeof on) != S_OK) fn(hwnd, 19, &on, sizeof on); /* DWMWA_USE_IMMERSIVE_DARK_MODE, before and after 20H1 */
  fn(hwnd, 35, &caption, sizeof caption);                                    /* DWMWA_CAPTION_COLOR (Windows 11) */
  fn(hwnd, 36, &text, sizeof text);                                          /* DWMWA_TEXT_COLOR */
  fn(hwnd, 34, &border, sizeof border);                                      /* DWMWA_BORDER_COLOR */
}

/* ------------------------------------------------------------------------------------------------------------------ */
/* NoirPicture: a PNG, scaled smoothly, with rounded corners                                                          */
/* ------------------------------------------------------------------------------------------------------------------ */

typedef struct {
  void *image;
  int radius;  /* device pixels */
  int border;
} PictureData;

static LRESULT CALLBACK PictureProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
  PictureData *pd = (PictureData *)GetWindowLongPtrW(hwnd, GWLP_USERDATA);
  switch (msg) {
    case WM_ERASEBKGND:
      return 1;
    case WM_PAINT:
    case WM_PRINTCLIENT: {
      PAINTSTRUCT ps;
      HDC dc = msg == WM_PAINT ? BeginPaint(hwnd, &ps) : (HDC)wp, mdc;
      RECT rc;
      HBITMAP bmp, ob;
      void *g;
      int w, h;
      GetClientRect(hwnd, &rc);
      w = rc.right;
      h = rc.bottom;
      mdc = CreateCompatibleDC(dc);
      bmp = CreateCompatibleBitmap(dc, w, h);
      ob = (HBITMAP)SelectObject(mdc, bmp);
      FillRect(mdc, &rc, g_brBg);
      g = pd && pd->image ? gp_graphics(mdc) : NULL;
      if (g) {
        void *path = gp_round_path(0.0f, 0.0f, (float)w, (float)h, (float)pd->radius);
        if (path) {
          gp.SetClipPath(g, path, 0);
          gp.DrawImageRect(g, pd->image, 0.0f, 0.0f, (float)w, (float)h);
          gp.DeletePath(path);
        } else {
          gp.DrawImageRect(g, pd->image, 0.0f, 0.0f, (float)w, (float)h);
        }
        gp.DeleteGraphics(g);
        if (pd->border) shape_round(mdc, &rc, pd->radius, CLR_NONE, C_LINE2, 255);
      } else if (pd && pd->border) {
        shape_round(mdc, &rc, pd->radius, C_SURFACE, C_LINE2, 255);
      }
      BitBlt(dc, 0, 0, w, h, mdc, 0, 0, SRCCOPY);
      SelectObject(mdc, ob);
      DeleteObject(bmp);
      DeleteDC(mdc);
      if (msg == WM_PAINT) EndPaint(hwnd, &ps);
      return 0;
    }
    case WM_NCHITTEST:
      return HTTRANSPARENT;
    case WM_DESTROY:
      if (pd) {
        if (pd->image && gp.DisposeImage) gp.DisposeImage(pd->image);
        HeapFree(GetProcessHeap(), 0, pd);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
      }
      break;
    default:
      break;
  }
  return DefWindowProcW(hwnd, msg, wp, lp);
}

/* ------------------------------------------------------------------------------------------------------------------ */
/* exported functions                                                                                                 */
/* ------------------------------------------------------------------------------------------------------------------ */

static UINT_PTR __cdecl plugin_callback(enum NSPIM event) {
  if (event == NSPIM_UNLOAD) {
    if (g_pictureClass) {
      UnregisterClassW(L"NoirPicture", g_hInst);
      g_pictureClass = 0;
    }
    free_resources();
    gp_stop();
    g_ready = 0;
  }
  return 0;
}

NSIS_EXPORT(Init) {
  WNDCLASSW wc;
  EXDLL_INIT();
  if (g_ready) return;
  if (extra && extra->RegisterPluginCallback) extra->RegisterPluginCallback((HMODULE)g_hInst, plugin_callback);
  g_main = hwndParent;
  g_dpi = get_dpi(hwndParent);
  gp_start();
  create_resources();
  memset(&wc, 0, sizeof wc);
  wc.lpfnWndProc = PictureProc;
  wc.hInstance = g_hInst;
  wc.hCursor = LoadCursor(NULL, IDC_ARROW);
  wc.lpszClassName = L"NoirPicture";
  g_pictureClass = RegisterClassW(&wc);
  g_ready = 1;
  dark_title_bar(g_main);
  subclass(g_main, ParentProc);
  SetPropW(g_main, PROP_DONE, (HANDLE)1);
  skin_tree(g_main);
  InvalidateRect(g_main, NULL, TRUE);
}

NSIS_EXPORT(Skin) {
  HWND root;
  EXDLL_INIT();
  root = pop_hwnd();
  if (!g_ready) return;
  skin_tree(root ? root : g_main);
  if (root && root != g_main && !GetPropW(root, PROP_DONE)) {
    subclass(root, ParentProc);
    SetPropW(root, PROP_DONE, (HANDLE)1);
  }
  InvalidateRect(root ? root : g_main, NULL, TRUE);
}

NSIS_EXPORT(Size) {
  int w, h;
  RECT r;
  MONITORINFO mi;
  HMONITOR mon;
  int x, y, ww, wh;
  DWORD style, ex;
  EXDLL_INIT();
  w = pop_int();
  h = pop_int();
  if (!g_ready || !g_main) return;
  r.left = r.top = 0;
  r.right = S(w);
  r.bottom = S(h);
  style = (DWORD)GetWindowLongW(g_main, GWL_STYLE);
  ex = (DWORD)GetWindowLongW(g_main, GWL_EXSTYLE);
  AdjustWindowRectEx(&r, style, FALSE, ex);
  ww = r.right - r.left;
  wh = r.bottom - r.top;
  mon = MonitorFromWindow(g_main, MONITOR_DEFAULTTONEAREST);
  mi.cbSize = sizeof mi;
  GetMonitorInfoW(mon, &mi);
  x = mi.rcWork.left + ((mi.rcWork.right - mi.rcWork.left) - ww) / 2;
  y = mi.rcWork.top + ((mi.rcWork.bottom - mi.rcWork.top) - wh) / 2;
  SetWindowPos(g_main, NULL, x, y, ww, wh, SWP_NOZORDER | SWP_NOACTIVATE);
}

NSIS_EXPORT(Chrome) {
  int hh, fh;
  EXDLL_INIT();
  hh = pop_int();
  fh = pop_int();
  if (!g_ready) return;
  g_headerH = S(hh);
  g_footerH = S(fh);
  if (g_main) RedrawWindow(g_main, NULL, NULL, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN);
}

NSIS_EXPORT(Place) {
  HWND hwnd;
  int x, y, w, h;
  EXDLL_INIT();
  hwnd = pop_hwnd();
  x = pop_int();
  y = pop_int();
  w = pop_int();
  h = pop_int();
  if (!g_ready || !hwnd) return;
  SetWindowPos(hwnd, NULL, S(x), S(y), S(w), S(h), SWP_NOZORDER | SWP_NOACTIVATE);
}

NSIS_EXPORT(Style) {
  HWND hwnd;
  wchar_t name[32];
  int st = ST_DEFAULT;
  EXDLL_INIT();
  hwnd = pop_hwnd();
  pop_string(name, 32);
  if (!g_ready || !hwnd) return;
  if (!_wcsicmp(name, L"title")) st = ST_TITLE;
  else if (!_wcsicmp(name, L"lead")) st = ST_LEAD;
  else if (!_wcsicmp(name, L"body")) st = ST_BODY;
  else if (!_wcsicmp(name, L"muted")) st = ST_MUTED;
  else if (!_wcsicmp(name, L"faint")) st = ST_FAINT;
  else if (!_wcsicmp(name, L"accent")) st = ST_ACCENT;
  else if (!_wcsicmp(name, L"link")) st = ST_LINK;
  else if (!_wcsicmp(name, L"brand")) st = ST_BRAND;
  else if (!_wcsicmp(name, L"head-title")) st = ST_HEAD_TITLE;
  else if (!_wcsicmp(name, L"head-sub")) st = ST_HEAD_SUB;
  else if (!_wcsicmp(name, L"counter")) st = ST_COUNTER;
  else if (!_wcsicmp(name, L"cap-title")) st = ST_CAP_TITLE;
  else if (!_wcsicmp(name, L"cap")) st = ST_CAP;
  else if (!_wcsicmp(name, L"desc")) st = ST_DESC;
  SetPropW(hwnd, PROP_STYLE, (HANDLE)(INT_PTR)st);
  SendMessageW(hwnd, WM_SETFONT, (WPARAM)g_font[st], TRUE);
  if (st == ST_LINK) {
    wchar_t cls[16];
    if (GetClassNameW(hwnd, cls, 16) && !_wcsicmp(cls, L"Button")) {
      subclass(hwnd, LinkButtonProc);
    } else {
      LONG_PTR s = GetWindowLongPtrW(hwnd, GWL_STYLE);
      SetWindowLongPtrW(hwnd, GWL_STYLE, s | SS_NOTIFY);
      subclass(hwnd, LinkProc);
    }
  }
  SetPropW(hwnd, PROP_DONE, (HANDLE)1);
  InvalidateRect(hwnd, NULL, TRUE);
}

NSIS_EXPORT(Role) {
  HWND hwnd;
  wchar_t name[32];
  int role = ROLE_SECONDARY;
  EXDLL_INIT();
  hwnd = pop_hwnd();
  pop_string(name, 32);
  if (!g_ready || !hwnd) return;
  if (!_wcsicmp(name, L"primary")) role = ROLE_PRIMARY;
  else if (!_wcsicmp(name, L"prev")) role = ROLE_PREV;
  else if (!_wcsicmp(name, L"next")) role = ROLE_NEXT;
  SetPropW(hwnd, PROP_ROLE, (HANDLE)(INT_PTR)role);
  InvalidateRect(hwnd, NULL, TRUE);
}

NSIS_EXPORT(Picture) {
  HWND parent, pic;
  wchar_t file[MAX_PATH], b[16];
  int x, y, w, h, radius, border;
  PictureData *pd;
  EXDLL_INIT();
  parent = pop_hwnd();
  pop_string(file, MAX_PATH);
  x = pop_int();
  y = pop_int();
  w = pop_int();
  h = pop_int();
  radius = pop_int();
  pop_string(b, 16);
  border = to_int(b);
  if (!g_ready || !parent) {
    push_string(L"0");
    return;
  }
  pd = (PictureData *)HeapAlloc(GetProcessHeap(), HEAP_ZERO_MEMORY, sizeof *pd);
  pd->radius = S(radius);
  pd->border = border;
  if (gp.ok && gp.LoadBitmap) gp.LoadBitmap(file, &pd->image);
  pic = CreateWindowExW(0, L"NoirPicture", L"", WS_CHILD | WS_VISIBLE, S(x), S(y), S(w), S(h), parent, NULL, g_hInst, NULL);
  if (!pic) {
    if (pd->image && gp.DisposeImage) gp.DisposeImage(pd->image);
    HeapFree(GetProcessHeap(), 0, pd);
    push_string(L"0");
    return;
  }
  SetWindowLongPtrW(pic, GWLP_USERDATA, (LONG_PTR)pd);
  SetWindowPos(pic, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
  {
    wchar_t out[32];
    swprintf(out, 32, L"%d", (int)(INT_PTR)pic);
    push_string(out);
  }
}

NSIS_EXPORT(Scale) {
  wchar_t out[16];
  EXDLL_INIT();
  swprintf(out, 16, L"%d", MulDiv(g_dpi, 100, 96));
  push_string(out);
}

typedef struct {
  FILE *f;
  HWND root;
} DumpCtx;
static BOOL CALLBACK dump_child(HWND hwnd, LPARAM lp) {
  DumpCtx *c = (DumpCtx *)lp;
  wchar_t cls[64], text[128];
  RECT r;
  POINT p = {0, 0};
  int depth = 0;
  HWND up = hwnd;
  GetClassNameW(hwnd, cls, 64);
  GetWindowTextW(hwnd, text, 128);
  GetWindowRect(hwnd, &r);
  ClientToScreen(c->root, &p);
  while ((up = GetParent(up)) != NULL && up != c->root) depth++;
  fwprintf(c->f, L"%*s%ld id=%d class=%ls style=%08lx ex=%08lx rect=%ld,%ld %ldx%ld %ls text=\"%ls\"\n", depth * 2, L"", (long)(INT_PTR)hwnd, ctl_id(hwnd), cls,
           (unsigned long)GetWindowLongW(hwnd, GWL_STYLE), (unsigned long)GetWindowLongW(hwnd, GWL_EXSTYLE), r.left - p.x, r.top - p.y, r.right - r.left, r.bottom - r.top,
           IsWindowVisible(hwnd) ? L"visible" : L"hidden", text);
  return TRUE;
}
NSIS_EXPORT(Dump) {
  wchar_t path[MAX_PATH];
  DumpCtx c;
  EXDLL_INIT();
  pop_string(path, MAX_PATH);
  c.f = _wfopen(path, L"a, ccs=UTF-8");
  if (!c.f) return;
  c.root = g_main ? g_main : hwndParent;
  fwprintf(c.f, L"--- dpi=%d scale=%d%% main=%ld\n", g_dpi, MulDiv(g_dpi, 100, 96), (long)(INT_PTR)c.root);
  EnumChildWindows(c.root, dump_child, (LPARAM)&c);
  fclose(c.f);
}

BOOL WINAPI DllMain(HINSTANCE inst, DWORD reason, LPVOID reserved) {
  (void)reserved;
  if (reason == DLL_PROCESS_ATTACH) g_hInst = inst;
  return TRUE;
}
