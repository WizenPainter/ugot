// Loads a page made by html.rs in the same kind of web view as web.rs and
// reports what happened. Run by webview.sh.
import WebKit
class Nav: NSObject, WKNavigationDelegate {
  var script = ""
  func webView(_ w: WKWebView, decidePolicyFor a: WKNavigationAction, decisionHandler h: @escaping (WKNavigationActionPolicy) -> Void) {
    let u = a.request.url?.absoluteString ?? ""
    let ok = a.navigationType == .other && (u.isEmpty || u.hasPrefix("about:"))
    if !ok { print("refused", a.navigationType == .linkActivated ? "click" : "other", a.sourceFrame.isMainFrame ? "from our page" : "from the mail", u) }
    h(ok ? .allow : .cancel)
  }
  func webView(_ w: WKWebView, didFinish n: WKNavigation!) {
    w.evaluateJavaScript(script) { _, e in if let e { print("script error", e) } }
    DispatchQueue.main.asyncAfter(deadline: .now() + 3) {
      w.evaluateJavaScript("(()=>{const f=document.querySelector('iframe'),d=f.contentDocument;for(const i of ['file','person','top','link'])d.getElementById(i).click();const p=document.querySelector('.av');p.click();p.dispatchEvent(new MouseEvent('contextmenu',{bubbles:true,cancelable:true}));return JSON.stringify({visible:!!d.querySelector('#ok'),height:f.offsetHeight,ran:document.title+d.title,target:d.querySelector('#link').getAttribute('target'),title:d.querySelector('#link').title,csp:d.URL,escaped:!!document.getElementById('escaped'),ours:[...document.querySelectorAll('a')].filter(a=>!/^ugot-person:[12]\\/[frtcb]\\/0$/.test(a.getAttribute('href'))).map(a=>a.href)})})()") { r, e in
        print("page", r ?? "\(e!)"); 
        w.evaluateJavaScript("(()=>{const f=[...document.querySelectorAll('iframe')].pop(),l=f.contentDocument.querySelector('#link');l.scrollIntoView();const a=f.getBoundingClientRect(),b=l.getBoundingClientRect();return [a.x+b.x+5,a.y+b.y+5]})()") { r, _ in
          let p = r as! [Double]; print("a real click on a link in the mail")
          for t in [NSEvent.EventType.mouseMoved, .leftMouseDown, .leftMouseUp] { win.sendEvent(NSEvent.mouseEvent(with: t, location: NSPoint(x: p[0], y: 600 - p[1]), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: win.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!) }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { exit(0) } }
    }
  }
}
let c = WKWebViewConfiguration(); c.websiteDataStore = .nonPersistent(); c.defaultWebpagePreferences.allowsContentJavaScript = false
let w = WKWebView(frame: NSRect(x: 0, y: 0, width: 700, height: 600), configuration: c), nav = Nav()
nav.script = try! String(contentsOfFile: CommandLine.arguments[2], encoding: .utf8); w.navigationDelegate = nav
NSApplication.shared.setActivationPolicy(.prohibited)
let win = NSWindow(contentRect: NSRect(x: -3000, y: -3000, width: 700, height: 600), styleMask: [.borderless], backing: .buffered, defer: false); win.contentView = w; win.orderBack(nil)
w.loadHTMLString(try! String(contentsOfFile: CommandLine.arguments[1], encoding: .utf8), baseURL: nil)
DispatchQueue.main.asyncAfter(deadline: .now() + 20) { print("timeout"); exit(1) }
NSApplication.shared.run()
