import CoreGraphics
import Foundation
import SwiftUI

extension Color {
  fileprivate init(rgb: UInt32) {
    self.init(
      red: Double(rgb >> 16) / 255, green: Double(rgb >> 8 & 255) / 255,
      blue: Double(rgb & 255) / 255)
  }
}

struct Appearance {
  static let names = ["System", "Mist", "Rose", "Dusk", "Graphite"]
  let top: Color
  let bottom: Color
  let accent: Color
  let ink: Color
  let sub: Color
  let selected: Color
  let field: Color
  let card: Color
  let edge: Color
  let scheme: ColorScheme?
  var wash: LinearGradient {
    LinearGradient(colors: [top, bottom], startPoint: .topLeading, endPoint: .bottomTrailing)
  }

  init(_ value: String, _ ambient: ColorScheme) {
    let palette: (UInt32, UInt32, UInt32)
    switch value {
    case "Mist":
      palette = (0xe4eaf3, 0xdedff0, 0x455b9a)
      scheme = .light
    case "Rose":
      palette = (0xf2e5e3, 0xe8e1eb, 0x8c4973)
      scheme = .light
    case "Dusk":
      palette = (0x282e40, 0x353247, 0xb7c5ff)
      scheme = .dark
    case "Graphite":
      palette = (0x252629, 0x202124, 0xb1caff)
      scheme = .dark
    default:
      palette = ambient == .dark ? (0x242832, 0x272732, 0xaabffc) : (0xe9ecf3, 0xe2e4ef, 0x495995)
      scheme = nil
    }
    top = Color(rgb: palette.0)
    bottom = Color(rgb: palette.1)
    accent = Color(rgb: palette.2)
    let dark = (scheme ?? ambient) == .dark
    ink = Color(rgb: dark ? 0xf1f2f7 : 0x252737)
    sub = Color(rgb: dark ? 0xc9ccd9 : 0x505568)
    selected = Color.white.opacity(dark ? 0.145 : 0.89)
    field = Color.white.opacity(dark ? 0.085 : 0.46)
    card = Color(rgb: dark ? 0x30333e : 0xf9fafd)
    edge = Color.white.opacity(dark ? 0.10 : 0.57)
  }
}

private struct AppearanceKey: EnvironmentKey {
  static let defaultValue = Appearance("System", .light)
}

extension EnvironmentValues {
  var look: Appearance {
    get { self[AppearanceKey.self] }
    set { self[AppearanceKey.self] = newValue }
  }
}

struct SymbolButton: View {
  let label: String
  let symbol: String
  var enabled = true
  let action: () -> Void
  @Environment(\.look) private var look

  init(_ label: String, _ symbol: String, enabled: Bool = true, action: @escaping () -> Void) {
    self.label = label
    self.symbol = symbol
    self.enabled = enabled
    self.action = action
  }
  var body: some View {
    Button(action: action) {
      Image(systemName: symbol).font(.system(size: 17, weight: .medium))
        .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .foregroundStyle(look.sub.opacity(enabled ? 1 : 0.34))
    .accessibilityLabel(label)
    .disabled(!enabled)
  }
}

struct SiteBadge: View {
  let host: String
  var size: CGFloat = 20
  var icon: SiteIcon? = nil

  // The reader hands us straight-alpha BGRA, never a site-supplied image file.
  private var image: CGImage? {
    guard let icon, (1...64).contains(icon.width), (1...64).contains(icon.height),
      icon.bgra.count == Int(icon.width * icon.height * 4),
      let provider = CGDataProvider(data: icon.bgra as CFData),
      let space = CGColorSpace(name: CGColorSpace.sRGB)
    else { return nil }
    let format = CGBitmapInfo.byteOrder32Little.union(
      CGBitmapInfo(rawValue: CGImageAlphaInfo.first.rawValue))
    return CGImage(
      width: Int(icon.width), height: Int(icon.height), bitsPerComponent: 8, bitsPerPixel: 32,
      bytesPerRow: Int(icon.width) * 4, space: space, bitmapInfo: format, provider: provider,
      decode: nil, shouldInterpolate: true, intent: .defaultIntent)
  }

  var body: some View {
    if let image {
      Image(decorative: image, scale: 1).resizable().aspectRatio(contentMode: .fit)
        .frame(width: size, height: size).accessibilityHidden(true)
    } else {
      initials
    }
  }

  private var initials: some View {
    let name = host.hasPrefix("www.") ? String(host.dropFirst(4)) : host
    let hue = name.utf8.reduce(35) { ($0 * 31 + Int($1)) % 360 }
    let base = Color(hue: Double(hue) / 360, saturation: 0.43, brightness: 0.66)
    return ZStack {
      RoundedRectangle(cornerRadius: size * 0.31, style: .continuous).fill(base)
      Text(String(name.prefix(1)).uppercased()).font(
        .system(size: size * 0.60, weight: .semibold, design: .rounded)
      )
      .foregroundStyle(.white)
    }.frame(width: size, height: size).accessibilityHidden(true)
  }
}

struct Landing: View {
  let browser: Browsing
  @Environment(\.look) private var look
  var body: some View {
    GeometryReader { area in
      ZStack {
        LinearGradient(
          colors: [Color(rgb: 0x283952), Color(rgb: 0x756689)], startPoint: .top, endPoint: .bottom)
        if browser.prefs.wallpaper {
          Image("stillwater.jpg").resizable().scaledToFill().frame(
            width: area.size.width, height: area.size.height
          ).clipped()
        }
        LinearGradient(
          colors: [.black.opacity(0.10), .black.opacity(0.18), .clear], startPoint: .top,
          endPoint: .bottom)
        VStack(spacing: 6) {
          TimelineView(.everyMinute) { time in
            Text(time.date, format: .dateTime.hour(.twoDigits(amPM: .omitted)).minute())
              .font(
                .system(
                  size: min(86, max(52, area.size.width * 0.18)), weight: .thin, design: .rounded)
              )
              .monospacedDigit().minimumScaleFactor(0.55).lineLimit(1)
            Text(time.date, format: .dateTime.weekday(.wide).month(.wide).day())
              .font(.subheadline.weight(.medium))
          }
          if !browser.docked && !browser.reveal {
            Button {
              browser.sheet = browser.newTabPanel
            } label: {
              Label("Search or enter an address", systemImage: "magnifyingglass")
                .font(.callout.weight(.medium)).padding(.horizontal, 21)
                .frame(minHeight: 48).background(.black.opacity(0.24), in: Capsule())
                .overlay(Capsule().stroke(.white.opacity(0.32), lineWidth: 0.7))
            }.buttonStyle(.plain).padding(.top, 18)
          }
        }.foregroundStyle(.white).shadow(color: .black.opacity(0.34), radius: 12, y: 3)
          .padding(16).offset(y: area.size.height * -0.11)
      }.frame(width: area.size.width, height: area.size.height)
        .overlay(alignment: .bottomTrailing) {
          if browser.docked || !browser.reveal {
            Button {
              browser.sheet = .settings
            } label: {
              Image(systemName: "slider.horizontal.3").frame(width: 44, height: 44)
                .background(.black.opacity(0.2), in: Circle()).foregroundStyle(.white)
            }.accessibilityLabel("Customize").padding(14)
          }
        }
    }
  }
}
