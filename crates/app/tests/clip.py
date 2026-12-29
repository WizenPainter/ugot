"""Keeps everything that is on the clipboard of this Mac and puts it back, for window tests that copy for real."""
import subprocess
CLIP = r"""ObjC.import('AppKit');
function run([what, file]) { const p = $.NSPasteboard.generalPasteboard;
  if (what == 'text') return ObjC.unwrap(p.stringForType('public.utf8-plain-text')) || '';
  if (what == 'save') { const all = $.NSMutableArray.array; const items = p.pasteboardItems;
    for (let i = 0; i < items.count; i++) { const it = items.objectAtIndex(i), d = $.NSMutableDictionary.dictionary;
      for (let j = 0; j < it.types.count; j++) { const t = it.types.objectAtIndex(j), v = it.dataForType(t); if (!v.isNil()) d.setObjectForKey(v, t) } all.addObject(d) }
    return String(all.writeToFileAtomically(file, true)) }
  const all = $.NSArray.arrayWithContentsOfFile(file), out = $.NSMutableArray.array;
  for (let i = 0; i < all.count; i++) { const d = all.objectAtIndex(i), it = $.NSPasteboardItem.alloc.init, k = d.allKeys;
    for (let j = 0; j < k.count; j++) it.setDataForType(d.objectForKey(k.objectAtIndex(j)), k.objectAtIndex(j)); out.addObject(it) }
  p.clearContents; if (out.count) p.writeObjects(out); return 'true' }"""
def clip(*a): return subprocess.run(["osascript", "-l", "JavaScript", "-e", CLIP, *a], capture_output=True, text=True, check=True).stdout[:-1]
