#!/usr/bin/env bash
# Draws assets/AppIcon.icns.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"; . "$ROOT/scripts/sdk.sh"
T="$(mktemp -d)"; mkdir -p "$T/AppIcon.iconset" "$ROOT/assets"
cat > "$T/i.swift" <<'S'
import AppKit
for (px, name) in [(16,"16x16"),(32,"16x16@2x"),(32,"32x32"),(64,"32x32@2x"),(128,"128x128"),(256,"128x128@2x"),(256,"256x256"),(512,"256x256@2x"),(512,"512x512"),(1024,"512x512@2x")] {
    let r = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: r)
    let t = NSAffineTransform(); t.scale(by: CGFloat(px) / 1024); t.concat()
    let box = NSBezierPath(roundedRect: NSRect(x: 100, y: 100, width: 824, height: 824), xRadius: 186, yRadius: 186)
    NSGradient(starting: NSColor(srgbRed: 0.56, green: 0.73, blue: 0.71, alpha: 1), ending: NSColor(srgbRed: 0.04, green: 0.27, blue: 0.30, alpha: 1))!.draw(in: box, angle: -80)
    box.addClip()
    // The water line, and the pointer going through it.
    NSColor(srgbRed: 0.05, green: 0.36, blue: 0.39, alpha: 0.55).setFill()
    let w = NSBezierPath(); w.move(to: NSPoint(x: 100, y: 470)); w.curve(to: NSPoint(x: 924, y: 470), controlPoint1: NSPoint(x: 380, y: 580), controlPoint2: NSPoint(x: 640, y: 360)); w.line(to: NSPoint(x: 924, y: 100)); w.line(to: NSPoint(x: 100, y: 100)); w.close(); w.fill()
    let p = NSBezierPath(); p.move(to: NSPoint(x: 700, y: 268)); p.line(to: NSPoint(x: 330, y: 480)); p.line(to: NSPoint(x: 498, y: 540)); p.line(to: NSPoint(x: 590, y: 700)); p.close()
    p.lineJoinStyle = .round; p.lineWidth = 46; NSColor.white.setStroke(); p.stroke()
    NSColor(srgbRed: 1, green: 0.353, blue: 0.212, alpha: 1).setFill(); p.fill()
    try! r.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: CommandLine.arguments[1] + "/icon_\(name).png"))
}
S
swiftc -O "$T/i.swift" -o "$T/i"; "$T/i" "$T/AppIcon.iconset"
iconutil -c icns "$T/AppIcon.iconset" -o "$ROOT/assets/AppIcon.icns"; cp "$T/AppIcon.iconset/icon_512x512.png" "$ROOT/assets/icon.png"; rm -rf "$T"
