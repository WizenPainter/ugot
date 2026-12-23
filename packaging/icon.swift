// Draws the app icon: an envelope whose flap is a forward arrow. Usage: icon OUT.iconset
import AppKit
let out = CommandLine.arguments[1]
try! FileManager.default.createDirectory(atPath: out, withIntermediateDirectories: true)
for (name, px) in [("16x16",16),("16x16@2x",32),("32x32",32),("32x32@2x",64),("128x128",128),("128x128@2x",256),("256x256",256),("256x256@2x",512),("512x512",512),("512x512@2x",1024)] {
  let r = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
  NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: r)
  let t = NSAffineTransform(); t.scale(by: CGFloat(px) / 1024); t.concat()
  let tile = NSBezierPath(roundedRect: NSRect(x: 100, y: 100, width: 824, height: 824), xRadius: 186, yRadius: 186)
  NSGradient(starting: NSColor(srgbRed: 0.94, green: 0.50, blue: 0.34, alpha: 1), ending: NSColor(srgbRed: 0.76, green: 0.28, blue: 0.14, alpha: 1))!.draw(in: tile, angle: -90)
  NSColor(srgbRed: 1, green: 0.98, blue: 0.95, alpha: 1).setFill()
  NSBezierPath(roundedRect: NSRect(x: 252, y: 332, width: 520, height: 360), xRadius: 44, yRadius: 44).fill()
  let flap = NSBezierPath(); flap.lineWidth = 40; flap.lineCapStyle = .round; flap.lineJoinStyle = .round
  flap.move(to: NSPoint(x: 296, y: 640)); flap.line(to: NSPoint(x: 512, y: 480)); flap.line(to: NSPoint(x: 728, y: 640))
  NSColor(srgbRed: 0.79, green: 0.32, blue: 0.17, alpha: 1).setStroke(); flap.stroke()
  try! r.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: "\(out)/icon_\(name).png"))
}
