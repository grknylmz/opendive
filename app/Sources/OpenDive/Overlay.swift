import SwiftUI

/// OpenDive's own pointer, rings and notes, drawn above everything without taking clicks.
struct OverlayView: View {
    var m: AppModel
    /// The screen's frame with the origin at the top left of the main screen, as Core counts.
    var screen: CGRect
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        ZStack(alignment: .topLeading) {
            Color.clear
            ForEach(m.marks) { mark(($0)) }
            if m.running, let p = m.pointer, screen.contains(p) {
                Pointer().frame(width: 26, height: 26)
                    .offset(x: p.x - screen.minX, y: p.y - screen.minY)
                    .animation(still ? nil : .easeOut(duration: m.speed == "deliberate" ? 0.45 : m.speed == "fast" ? 0.06 : 0.13), value: p)
            }
        }
        .frame(width: screen.width, height: screen.height).accessibilityHidden(true)
    }

    @ViewBuilder private func mark(_ k: Mark) -> some View {
        if k.kind == "note" {
            if screen.minX == 0 && screen.minY == 0 {
                label(k.text).offset(x: screen.width / 2 - 140, y: screen.height - 190)
            }
        } else if screen.intersects(k.frame) {
            let f = k.frame.offsetBy(dx: -screen.minX, dy: -screen.minY).insetBy(dx: -7, dy: -7)
            RoundedRectangle(cornerRadius: k.kind == "circle" ? min(f.width, f.height) / 2 : 11, style: .continuous)
                .strokeBorder(Color.dive, lineWidth: 3).shadow(color: .white.opacity(0.7), radius: 1)
                .frame(width: f.width, height: f.height).offset(x: f.minX, y: f.minY)
            if !k.text.isEmpty {
                let place = Self.tip(f, screen.size)
                label(k.text).offset(x: place.x, y: place.y)
            }
        }
    }

    /// Beside the control where there is room: left, right, below, then above.
    static func tip(_ f: CGRect, _ s: CGSize) -> CGPoint {
        let w: CGFloat = 230, h: CGFloat = 76, gap: CGFloat = 10
        if f.minX - w - gap > 0 { return CGPoint(x: f.minX - w - gap, y: max(34, f.midY - h / 2)) }
        if f.maxX + gap + w < s.width { return CGPoint(x: f.maxX + gap, y: max(34, f.midY - h / 2)) }
        if f.maxY + gap + h < s.height { return CGPoint(x: max(8, min(f.midX - w / 2, s.width - w - 8)), y: f.maxY + gap) }
        return CGPoint(x: max(8, min(f.midX - w / 2, s.width - w - 8)), y: max(34, f.minY - gap - h))
    }

    private func label(_ t: String) -> some View {
        Text(t).font(.system(size: 14, weight: .semibold)).foregroundStyle(Color(red: 0.165, green: 0.04, blue: 0.01))
            .padding(.horizontal, 12).padding(.vertical, 9).frame(maxWidth: 230, alignment: .leading).fixedSize(horizontal: false, vertical: true)
            .background(Color.dive, in: RoundedRectangle(cornerRadius: 10, style: .continuous)).shadow(radius: 5, y: 2)
            .frame(width: 230, alignment: .leading)
    }
}

struct Pointer: View {
    var body: some View {
        Path { p in
            p.move(to: CGPoint(x: 0, y: 0)); p.addLine(to: CGPoint(x: 17, y: 10)); p.addLine(to: CGPoint(x: 9, y: 12)); p.addLine(to: CGPoint(x: 5, y: 20)); p.closeSubpath()
        }
        .fill(Color.dive).stroke(.white, style: StrokeStyle(lineWidth: 2, lineJoin: .round)).shadow(color: .black.opacity(0.4), radius: 2, y: 1)
    }
}
