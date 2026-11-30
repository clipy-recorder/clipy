"""X11 test window with a white control at (40, 40); stdin drives each move/click."""
import ctypes
import sys
import time

x = ctypes.CDLL("libX11.so.6")
xt = ctypes.CDLL("libXtst.so.6")
display_ptr, window_id = ctypes.c_void_p, ctypes.c_ulong
integer, unsigned = ctypes.c_int, ctypes.c_uint


def bind(lib, name, args, result=integer):
    function = getattr(lib, name)
    function.argtypes = args
    function.restype = result
    return function


display = bind(x, "XOpenDisplay", [ctypes.c_char_p], display_ptr)(None)
if not display:
    sys.exit("XOpenDisplay failed")
root = bind(x, "XDefaultRootWindow", [display_ptr], window_id)(display)
create = bind(x, "XCreateSimpleWindow", [display_ptr, window_id, integer, integer,
              unsigned, unsigned, unsigned, window_id, window_id], window_id)
window = create(display, root, 0, 0, 200, 200, 0, 0, 0)
control = create(display, window, 24, 24, 32, 32, 0, 0, 0xffffff)
show = bind(x, "XMapWindow", [display_ptr, window_id])
sync = bind(x, "XSync", [display_ptr, integer])
move = bind(x, "XMoveWindow", [display_ptr, window_id, integer, integer])
resize = bind(x, "XResizeWindow", [display_ptr, window_id, unsigned, unsigned])
motion = bind(xt, "XTestFakeMotionEvent", [display_ptr, integer, integer, integer, window_id])
button = bind(xt, "XTestFakeButtonEvent", [display_ptr, unsigned, integer, window_id])
show(display, control)
show(display, window)
sync(display, 0)
print(hex(window), flush=True)

for line in sys.stdin:
    fields = line.split()
    offset, size = map(int, fields[:2])
    move(display, window, offset, 0)
    resize(display, window, size, size)
    motion(display, -1, offset + 40, 40, 0)
    if fields[2:] == ["move"]:
        sync(display, 0)
        print("moved", flush=True)
        continue
    button(display, 1, 1, 0)
    sync(display, 0)
    time.sleep(0.22)  # several pointer polls
    button(display, 1, 0, 0)
    sync(display, 0)
    print("released", flush=True)
