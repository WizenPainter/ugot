"""Puts a copy of the toolkit's macOS package without Apple's private functions next to the source given."""
import json, pathlib, shutil, subprocess, sys
src = pathlib.Path(sys.argv[1]); name = "gpui_platform_macos"
meta = json.loads(subprocess.run(["cargo", "+1.100.1", "metadata", "--format-version", "1", "--offline", "--manifest-path", src / "Cargo.toml"], check=True, capture_output=True).stdout)
[found] = [p for p in meta["packages"] if p["name"] == name]
to = src / "toolkit"; shutil.rmtree(to, ignore_errors=True); shutil.copytree(pathlib.Path(found["manifest_path"]).parent, to)
f = to / "src/window.rs"; s = f.read_text()
def swap(old, new):
    global s
    if s.count(old) != 1: sys.exit(f"The toolkit changed, look again at: {old[:70]}")
    s = s.replace(old, new)
swap("""            decl.add_method(
                sel!(_opaqueRectForWindowMoveWhenInTitlebar),
                opaque_rect_for_window_move_when_in_titlebar as extern "C" fn(_, Sel) -> NSRect,
            );
""", "")
swap("""            decl.add_method(
                sel!(_windowRestorationOptions),
                window_state_unarchiver_restoration_options
                    as extern "C" fn(_, Sel) -> *mut AnyObject,
            );
""", "")
swap("msg_send![window, respondsToSelector: sel!(_zoomFill:)]", "Bool::NO")
swap("msg_send![window, _zoomFill: ptr::null_mut::<AnyObject>()]", "msg_send![window, zoom: ptr::null_mut::<AnyObject>()]")
swap("_windowResizeNorthWestSouthEastCursor]", "arrowCursor]")
swap("_windowResizeNorthEastSouthWestCursor]", "arrowCursor]")
f.write_text(s)
with open(src / "Cargo.toml", "a") as t: t.write(f'\n[patch.crates-io]\n{name} = {{ path = "toolkit" }}\n')
