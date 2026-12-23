// 假的 X11 输入法（XIM），测 Linux 上的中文输入用：gcc tools/fake_xim.c -lX11 -o fake_xim
// 打字母组字，空格上屏（字典里两个词，别的原样），退格删一个，Esc 不要了；光标位置、焦点打印出来。
// 用法：fake_xim [callbacks|nothing]，应用那边 XMODIFIERS=@im=fake
#include <X11/Xatom.h>
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/keysym.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static Display *d;
static Window own, peer;
static Atom PROTO, CONNECT, DATA;
static int callbacks = 1, composing = 0, had = 0;
static unsigned im = 1, ic = 1, next_ic = 1;
static char pre[64];

typedef struct { unsigned char b[4096]; int n; } Buf;
static void p1(Buf *b, int v) { b->b[b->n++] = v; }
static void p2(Buf *b, int v) { p1(b, v & 255); p1(b, v >> 8 & 255); }
static void p4(Buf *b, unsigned v) { p2(b, v & 65535); p2(b, v >> 16); }
static void ps(Buf *b, const char *s, int n) { memcpy(b->b + b->n, s, n); b->n += n; }
static void pad(Buf *b, int n) { while (n++ & 3) p1(b, 0); }
static int g2(const unsigned char *b) { return b[0] | b[1] << 8; }
static unsigned g4(const unsigned char *b) { return g2(b) | (unsigned)g2(b + 2) << 16; }

static void out(int major, Buf *body) {
  Buf m = {.n = 0};
  while (body->n & 3) p1(body, 0);
  p1(&m, major), p1(&m, 0), p2(&m, body->n / 4), ps(&m, (char *)body->b, body->n);
  XEvent e = {0};
  e.xclient.type = ClientMessage, e.xclient.window = peer, e.xclient.message_type = PROTO;
  if (m.n <= 20) {
    e.xclient.format = 8, memcpy(e.xclient.data.b, m.b, m.n);
  } else {
    XChangeProperty(d, peer, DATA, XA_STRING, 8, PropModeAppend, m.b, m.n);
    e.xclient.format = 32, e.xclient.data.l[0] = m.n, e.xclient.data.l[1] = DATA;
  }
  XSendEvent(d, peer, False, 0, &e);
  XFlush(d);
}

static Buf ids(void) { Buf b = {.n = 0}; p2(&b, im), p2(&b, ic); return b; }

static void attr(Buf *b, int id, int type, const char *name) {
  int n = strlen(name);
  p2(b, id), p2(b, type), p2(b, n), ps(b, name, n), pad(b, 2 + n);
}

static void commit(const char *utf8) {
  XTextProperty t;
  char *list[] = {(char *)utf8};
  Xutf8TextListToTextProperty(d, list, 1, XCompoundTextStyle, &t);
  Buf b = ids();
  p2(&b, 3), p2(&b, t.nitems), ps(&b, (char *)t.value, t.nitems), pad(&b, 2 + t.nitems);
  out(63, &b);
  printf("上屏 %s\n", utf8);
}

static void draw(void) {
  if (!callbacks) return;
  if (!composing) { Buf b = ids(); out(73, &b); composing = 1; }
  int n = strlen(pre);
  Buf b = ids();
  p4(&b, n), p4(&b, 0), p4(&b, had), p4(&b, n ? 0 : 3);
  p2(&b, n), ps(&b, pre, n), pad(&b, 2 + n);
  p2(&b, 4 * n), p2(&b, 0);
  for (int i = 0; i < n; i++) p4(&b, 2);
  out(75, &b);
  had = n;
  if (!n) { Buf e = ids(); out(78, &e); composing = 0; }
}

// 按键：吃掉的返回 1
static int key(XKeyEvent *k) {
  char s[8] = {0};
  KeySym sym;
  XLookupString(k, s, 7, &sym, 0);
  int n = strlen(pre);
  if (k->type != KeyPress || k->state & (ControlMask | Mod1Mask | Mod4Mask)) return 0;
  if (s[0] >= 'a' && s[0] <= 'z' && n < 60) { pre[n] = s[0], pre[n + 1] = 0, draw(); return 1; }
  if (!n) return 0;
  if (sym == XK_BackSpace) { pre[n - 1] = 0, draw(); return 1; }
  if (sym == XK_Escape) { pre[0] = 0, draw(); return 1; }
  if (sym == XK_space || sym == XK_Return) {
    char w[64];
    strcpy(w, sym == XK_Return ? pre : !strcmp(pre, "nihao") ? "你好" : !strcmp(pre, "zhongwen") ? "中文" : pre);
    pre[0] = 0, draw(), commit(w);
  }
  return 1;
}

static void icattrs(const unsigned char *a, int n) {
  for (int i = 0; i + 4 <= n;) {
    int id = g2(a + i), len = g2(a + i + 2);
    if (id == 0) printf("样式 0x%x\n", g4(a + i + 4));
    if (id == 3) printf("光标 %d,%d\n", (short)g2(a + i + 4), (short)g2(a + i + 6));
    if (id == 4) icattrs(a + i + 4, len);
    i += 4 + len + (-len & 3);
  }
}

static void handle(const unsigned char *m) {
  const unsigned char *a = m + 4;
  Buf b = {.n = 0};
  switch (m[0]) {
  case 1: p2(&b, 1), p2(&b, 0), out(2, &b); break;
  case 3: out(4, &b); break;
  case 30: {
    Buf i = {.n = 0}, c = {.n = 0};
    attr(&i, 0, 10, "queryInputStyle");
    attr(&c, 0, 3, "inputStyle"), attr(&c, 1, 5, "clientWindow"), attr(&c, 2, 5, "focusWindow");
    attr(&c, 4, 0x7fff, "preeditAttributes"), attr(&c, 5, 0x7fff, "statusAttributes"), attr(&c, 3, 12, "spotLocation");
    p2(&b, im), p2(&b, i.n), ps(&b, (char *)i.b, i.n), p2(&b, c.n), p2(&b, 0), ps(&b, (char *)c.b, c.n);
    out(31, &b);
    XEvent ev = {0};
    (void)ev;
    break;
  }
  case 32: p2(&b, im), p2(&b, 0), out(33, &b); break;
  case 38: {  // 编码：要 COMPOUND_TEXT
    int n = g2(a + 2), at = -1, k = 0;
    for (int i = 4; i < 4 + n; i += 1 + a[i], k++)
      if (a[i] == 13 && !memcmp(a + i + 1, "COMPOUND_TEXT", 13)) at = k;
    p2(&b, im), p2(&b, 0), p2(&b, at), p2(&b, 0), out(39, &b);
    break;
  }
  case 40: p2(&b, im), p2(&b, 0), out(41, &b); break;
  case 42: p2(&b, im), p2(&b, 0), out(43, &b); break;
  case 44: {
    unsigned st[] = {XIMPreeditNothing | XIMStatusNothing, XIMPreeditNone | XIMStatusNone, XIMPreeditCallbacks | XIMStatusNothing};
    int n = callbacks ? 3 : 2;
    p2(&b, im), p2(&b, 8 + 4 * n), p2(&b, 0), p2(&b, 4 + 4 * n), p2(&b, n), p2(&b, 0);
    for (int i = 0; i < n; i++) p4(&b, st[i]);
    out(45, &b);
    break;
  }
  case 50: {
    ic = next_ic++;
    printf("建 %d\n", ic);
    icattrs(a + 4, g2(a + 2));
    b = ids(), out(51, &b);
    b = ids(), p4(&b, KeyPressMask | KeyReleaseMask), p4(&b, ~(KeyPressMask | KeyReleaseMask)), out(37, &b);
    break;
  }
  case 52: p2(&b, im), p2(&b, g2(a + 2)), out(53, &b); break;
  case 54: icattrs(a + 8, g2(a + 4)), b = ids(), out(55, &b); break;
  case 58: ic = g2(a + 2), printf("焦点 %d\n", ic); break;
  case 59: printf("失焦 %d\n", g2(a + 2)); break;
  case 60: {
    XEvent e = {0};
    const unsigned char *x = a + 8;  // xEvent：type, detail, seq, time, root, event, child, 坐标, state
    e.xkey.type = x[0] & 127, e.xkey.display = d, e.xkey.keycode = x[1], e.xkey.time = g4(x + 4);
    e.xkey.root = g4(x + 8), e.xkey.window = g4(x + 12), e.xkey.state = g2(x + 28);
    int sync = g2(a + 4) & 1, ate = key(&e.xkey);
    if (!ate) {
      Buf f = ids();
      p2(&f, 0), p2(&f, g2(a + 6)), ps(&f, (char *)x, 32), out(60, &f);
    }
    if (sync) b = ids(), out(62, &b);
    break;
  }
  case 61: b = ids(), out(62, &b); break;
  case 64: printf("重置\n"), pre[0] = 0, had = 0, b = ids(), p2(&b, 0), p2(&b, 0), out(65, &b); break;
  case 62: case 74: case 77: break;
  default: printf("没处理的消息 %d\n", m[0]);
  }
}

int main(int argc, char **argv) {
  setvbuf(stdout, 0, _IOLBF, 0);
  callbacks = argc < 2 || strcmp(argv[1], "nothing");
  if (!(d = XOpenDisplay(0))) return 1;
  own = XCreateSimpleWindow(d, DefaultRootWindow(d), 0, 0, 1, 1, 0, 0, 0);
  Atom server = XInternAtom(d, "@server=fake", 0), list = XInternAtom(d, "XIM_SERVERS", 0);
  Atom locales = XInternAtom(d, "LOCALES", 0), transport = XInternAtom(d, "TRANSPORT", 0);
  PROTO = XInternAtom(d, "_XIM_PROTOCOL", 0), CONNECT = XInternAtom(d, "_XIM_XCONNECT", 0), DATA = XInternAtom(d, "_fake_data", 0);
  XSetSelectionOwner(d, server, own, CurrentTime);
  XChangeProperty(d, DefaultRootWindow(d), list, XA_ATOM, 32, PropModePrepend, (unsigned char *)&server, 1);
  puts("好了");
  for (XEvent e;;) {
    XNextEvent(d, &e);
    if (e.type == SelectionRequest) {
      XSelectionRequestEvent *r = &e.xselectionrequest;
      const char *v = r->target == locales ? "@locale=zh_CN,en_US,C" : r->target == transport ? "@transport=X/" : "";
      XChangeProperty(d, r->requestor, r->property, r->target, 8, PropModeReplace, (unsigned char *)v, strlen(v));
      XEvent s = {0};
      s.xselection.type = SelectionNotify, s.xselection.requestor = r->requestor, s.xselection.selection = r->selection;
      s.xselection.target = r->target, s.xselection.property = r->property, s.xselection.time = r->time;
      XSendEvent(d, r->requestor, False, 0, &s);
      XFlush(d);
    } else if (e.type == ClientMessage && e.xclient.message_type == CONNECT) {
      peer = e.xclient.data.l[0];
      XEvent c = {0};
      c.xclient.type = ClientMessage, c.xclient.window = peer, c.xclient.message_type = CONNECT, c.xclient.format = 32;
      c.xclient.data.l[0] = own, c.xclient.data.l[3] = 20;
      XSendEvent(d, peer, False, 0, &c);
      XFlush(d);
      puts("连上");
    } else if (e.type == ClientMessage && e.xclient.message_type == PROTO) {
      if (e.xclient.format == 8) {
        handle((unsigned char *)e.xclient.data.b);
      } else {
        Atom t;
        int f;
        unsigned long n, left;
        unsigned char *v = 0;
        XGetWindowProperty(d, own, e.xclient.data.l[1], 0, 65536, True, AnyPropertyType, &t, &f, &n, &left, &v);
        for (unsigned long i = 0; v && i + 4 <= n; i += 4 + 4 * g2(v + i + 2)) handle(v + i);
        if (v) XFree(v);
      }
    }
  }
}
