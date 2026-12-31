// Single reader on the Blood UI thread. Never block the window waiting for
// an incomplete frame. Input and output use the same little-endian length prefix.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdint.h>

extern void *blood_win_hwnd_for_host(uint64_t);
extern uint32_t blood_win_set_titlebar(void *,float,uint32_t,const float *,uint32_t);

bool prism_narrow(uint64_t host) {
    HWND w = blood_win_hwnd_for_host(host);
    RECT box;
    return w && GetClientRect(w,&box) && box.right*96 <= 1080*GetDpiForWindow(w);
}

// Mirror the two Blood control groups in logical coordinates. The center and
// the 8 DIPs before the system buttons remain draggable, including at 150%.
void prism_frame(uint64_t host) {
    HWND w = blood_win_hwnd_for_host(host);
    RECT box;
    if (!w || !GetClientRect(w, &box)) return;
    unsigned dpi = GetDpiForWindow(w);
    static int last;
    static unsigned scale;
    if (!dpi || (box.right == last && scale == dpi)) return;
    float width = box.right * 96.f / dpi;
    float rects[] = {0,0,348,44, width-506,0,360,44};
    if (blood_win_set_titlebar(w,44,0,rects,2)) {
        last = box.right;
        scale = dpi;
    }
}

// Native popups retain Windows keyboard navigation and dismiss on Escape.
int32_t prism_menu(uint64_t host, int32_t which, int32_t flags) {
    HWND w = blood_win_hwnd_for_host(host);
    if (!w || which < 1 || which > 3) return 0;
    HMENU m = CreatePopupMenu();
    if (!m) return 0;
    if (which == 1) {
        AppendMenuW(m,0,1,L"&Project index");
        AppendMenuW(m,0,2,L"Open &folder...");
        AppendMenuW(m,MF_SEPARATOR,0,NULL);
        AppendMenuW(m,0,3,L"&Close window\tAlt+F4");
    } else if (which == 2) {
        AppendMenuW(m,0,4,L"Cu&t\tCtrl+X");
        AppendMenuW(m,0,5,L"&Copy\tCtrl+C");
        AppendMenuW(m,0,6,L"&Paste\tCtrl+V");
        AppendMenuW(m,0,7,L"Select &all\tCtrl+A");
    } else {
        AppendMenuW(m,flags&1?0:MF_GRAYED,8,L"&Back\tAlt+Left");
        AppendMenuW(m,flags&2?0:MF_GRAYED,9,L"&Forward\tAlt+Right");
        AppendMenuW(m,flags&4?0:MF_GRAYED,10,L"Toggle &sidebar\tCtrl+B");
        AppendMenuW(m,0,11,L"&Command palette\tCtrl+K");
        AppendMenuW(m,MF_SEPARATOR,0,NULL);
        AppendMenuW(m,0,13,L"&Updates");
        AppendMenuW(m,0,12,L"Switch &theme");
    }
    int dpi = GetDpiForWindow(w);
    POINT anchor = {MulDiv(102+44*(which-1),dpi,96),MulDiv(40,dpi,96)};
    ClientToScreen(w,&anchor);
    int id = TrackPopupMenu(m,TPM_RETURNCMD|TPM_NONOTIFY,anchor.x,anchor.y,0,w,NULL);
    DestroyMenu(m);
    if (id==3) PostMessageW(w,WM_CLOSE,0,0);
    return id;
}

int32_t prism_poll(uint8_t *dst, size_t capacity) {
    static uint32_t length, used;
    HANDLE input = GetStdHandle(STD_INPUT_HANDLE);
    DWORD available, n;
    if (!PeekNamedPipe(input, NULL, 0, NULL, &available, NULL)) return -1;
    if (!length) {
        if (available < sizeof length) return 0;
        if (!ReadFile(input, &length, sizeof length, &n, NULL) ||
            n != sizeof length || !length || length > capacity) return -1;
        available -= sizeof length;
    }
    if (length > capacity || used >= length) return -1;
    if (!available) return 0;
    DWORD want = length - used;
    if (!ReadFile(input, dst + used, min(want, available), &n, NULL) || !n) return -1;
    used += n;
    if (used < length) return -2;
    int32_t result = (int32_t)length;
    length = used = 0;
    return result;
}


bool prism_send(const uint8_t *data, size_t count) {
    if (!count || count > 524288) return false;
    HANDLE h=GetStdHandle(STD_OUTPUT_HANDLE);
    DWORD n, length=(DWORD)count;
    return WriteFile(h,&length,4,&n,NULL) && n==4 &&
           WriteFile(h,data,length,&n,NULL) && n==length;
}

bool prism_copy(const uint8_t *data, size_t count) {
    if (!count || count > 4194304) return false;
    int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, (LPCCH)data, (int)count, NULL, 0);
    if (!n) return false;
    HGLOBAL block=GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, (SIZE_T)(n+1)*sizeof(WCHAR));
    if (!block) return false;
    WCHAR *p=GlobalLock(block);
    if (!p) {GlobalFree(block);return false;}
    int written=MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, (LPCCH)data, (int)count, p,n);
    GlobalUnlock(block);
    if (written==n && OpenClipboard(GetActiveWindow())) {
        bool ok=EmptyClipboard() && SetClipboardData(CF_UNICODETEXT,block)!=NULL;
        CloseClipboard();
        if (ok) return true;
    }
    GlobalFree(block);
    return false;
}

// Blood's Windows field is single-line. Use a standard, owned Win32 text
// editor for long drafts, including multiline paste, undo and IME input.
typedef struct {
    HWND edit;
    HBRUSH background;
    HFONT font;
    COLORREF bg, fg;
    int answer;
} Editor;

static LRESULT CALLBACK editor_proc(HWND w, UINT msg, WPARAM wp, LPARAM lp) {
    Editor *s = (Editor *)GetWindowLongPtrW(w, GWLP_USERDATA);
    if (msg == WM_NCCREATE) {
        s = ((CREATESTRUCTW *)lp)->lpCreateParams;
        SetWindowLongPtrW(w, GWLP_USERDATA, (LONG_PTR)s);
    }
    if (!s) return DefWindowProcW(w,msg,wp,lp);
    switch (msg) {
        case WM_CTLCOLOREDIT:
            SetTextColor((HDC)wp, s->fg);
            SetBkColor((HDC)wp, s->bg);
            return (LRESULT)s->background;
        case WM_ERASEBKGND: {
            RECT rc; GetClientRect(w,&rc);
            FillRect((HDC)wp,&rc,s->background);
            return 1;
        }
        case WM_CLOSE: s->answer=IDCANCEL; return 0;
        case WM_COMMAND:
            if (LOWORD(wp)==IDOK || LOWORD(wp)==IDCANCEL) s->answer=LOWORD(wp);
            return 0;
    }
    return DefWindowProcW(w,msg,wp,lp);
}

int32_t prism_editor(const uint8_t *text,size_t len,uint8_t *out,size_t cap,bool light,bool newline) {
    if (len>65536 || cap>65536 || !cap) return -2;
    HWND parent=GetActiveWindow();
    if (!parent) return -2;
    HINSTANCE instance=GetModuleHandleW(NULL);
    WNDCLASSW wc={.lpfnWndProc=editor_proc,.hInstance=instance,
        .hCursor=LoadCursorW(NULL,MAKEINTRESOURCEW(32512)),.lpszClassName=L"PrismMultiline"};
    if (!RegisterClassW(&wc) && GetLastError()!=ERROR_CLASS_ALREADY_EXISTS) return -2;
    WCHAR *buf=HeapAlloc(GetProcessHeap(),HEAP_ZERO_MEMORY,(len*2+65542)*sizeof(WCHAR));
    if (!buf) return -2;
    int n=len ? MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,(LPCCH)text,(int)len,buf,(int)len) : 0;
    if (len && !n) {HeapFree(GetProcessHeap(),0,buf);return -2;}
    int end=0;
    WCHAR *initial=buf+len+1;
    for(int i=0;i<n;i++) {
        if (buf[i]=='\n' && (!i || buf[i-1]!='\r')) initial[end++]='\r';
        initial[end++]=buf[i];
    }
    if(newline){initial[end++]='\r';initial[end++]='\n';}
    if (end>65536) {HeapFree(GetProcessHeap(),0,buf);return -2;}
    RECT rc;GetWindowRect(parent,&rc);
    UINT dpi=GetDpiForWindow(parent);
    int width=MulDiv(650,dpi,96), height=MulDiv(380,dpi,96), pad=MulDiv(16,dpi,96);
    Editor s={.bg=light?RGB(250,247,240):RGB(33,31,28),.fg=light?RGB(39,35,31):RGB(243,235,220)};
    s.background=CreateSolidBrush(s.bg);
    s.font=CreateFontW(-MulDiv(15,dpi,96),0,0,0,FW_NORMAL,0,0,0,DEFAULT_CHARSET,
        0,0,CLEARTYPE_QUALITY,0,L"Segoe UI");
    int result=-2;
    HWND w=CreateWindowExW(WS_EX_DLGMODALFRAME,wc.lpszClassName,L"Prism   /   Edit draft     ·     Ctrl+Enter to keep changes",
        WS_POPUP|WS_CAPTION|WS_SYSMENU,(rc.left+rc.right-width)/2,(rc.top+rc.bottom-height)/2,
        width,height,parent,NULL,instance,&s);
    if (w) {
        GetClientRect(w,&rc);
        int y=rc.bottom-pad*3;
        s.edit=CreateWindowExW(0,L"EDIT",initial,WS_CHILD|WS_VISIBLE|WS_TABSTOP|ES_MULTILINE|ES_AUTOVSCROLL|ES_WANTRETURN|WS_VSCROLL,
            pad,pad,rc.right-2*pad,y-2*pad,w,(HMENU)100,instance,NULL);
        HWND save=CreateWindowExW(0,L"BUTTON",L"Keep draft",WS_CHILD|WS_VISIBLE|WS_TABSTOP|BS_DEFPUSHBUTTON,rc.right-8*pad,y,7*pad,2*pad,w,(HMENU)IDOK,instance,NULL);
        HWND cancel=CreateWindowExW(0,L"BUTTON",L"Cancel",WS_CHILD|WS_VISIBLE|WS_TABSTOP,rc.right-15*pad,y,6*pad,2*pad,w,(HMENU)IDCANCEL,instance,NULL);
        if (s.edit && save && cancel) {
            SendMessageW(s.edit,EM_SETLIMITTEXT,65536,0);
            SendMessageW(s.edit,WM_SETFONT,(WPARAM)s.font,TRUE);
            SendMessageW(save,WM_SETFONT,(WPARAM)s.font,TRUE);
            SendMessageW(cancel,WM_SETFONT,(WPARAM)s.font,TRUE);
            EnableWindow(parent,FALSE); ShowWindow(w,SW_SHOW); SetFocus(s.edit);
            SendMessageW(s.edit,EM_SETSEL,end,end); SendMessageW(s.edit,EM_SCROLLCARET,0,0);
            MSG msg;
            while (!s.answer) {
                int ok=GetMessageW(&msg,NULL,0,0);
                if (ok<=0) {if (!ok) PostQuitMessage((int)msg.wParam);break;}
                if (msg.message==WM_KEYDOWN && msg.wParam==VK_ESCAPE) break;
                if (msg.message==WM_KEYDOWN && (GetKeyState(VK_CONTROL)&0x8000)) {
                    if (msg.wParam==VK_RETURN){s.answer=IDOK;break;}
                    if (msg.wParam=='A'){SendMessageW(s.edit,EM_SETSEL,0,-1);continue;}
                }
                if (!IsDialogMessageW(w,&msg)){TranslateMessage(&msg);DispatchMessageW(&msg);}
            }
            result=-1;
            if (s.answer==IDOK) {
                n=GetWindowTextW(s.edit,buf,65537);
                int used=0;
                for(int i=0;i<n;i++) if (buf[i]!='\r') buf[used++]=buf[i];
                result=used ? WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,buf,used,(LPSTR)out,(int)cap,NULL,NULL) : 0;
                if (used && !result) result=-2;
            }
            EnableWindow(parent,TRUE);SetActiveWindow(parent);
        }
        DestroyWindow(w);
    }
    DeleteObject(s.font);DeleteObject(s.background);HeapFree(GetProcessHeap(),0,buf);
    return result;
}
