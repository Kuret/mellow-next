import SwiftUI

private struct PageView: View {
  let browser: Browsing
  let id: String
  @Environment(\.look) private var look

  var body: some View {
    let entry = browser.side.item(id)
    let page = browser.pages[id]
    ZStack {
      look.card
      if let page {
        if let message = page.failure {
          ContentUnavailableView {
            Label(message, systemImage: "exclamationmark.triangle")
          } description: {
            Text(page.url).lineLimit(4).textSelection(.enabled)
          } actions: {
            if !page.local {
              Button("Try again") { browser.retry(id) }.buttonStyle(.bordered)
            }
          }
        } else {
          WebSurface(page: page, browser: browser).id(page.key)
            .accessibilityHidden(page.stopped != nil)
          if let address = page.stopped {
            StoppedPage(page: page, address: address) { browser.leaveStopped(page) }
              .background(look.card)
          } else if page.loading {
            ProgressView(value: max(0.03, min(page.progress, 1.0)))
              .tint(look.accent).progressViewStyle(.linear)
              .frame(maxHeight: .infinity, alignment: .top).allowsHitTesting(false)
          }
        }
      } else if let entry {
        VStack(spacing: 16) {
          SiteBadge(host: entry.host, size: 36, icon: browser.icons.lookup(entry))
          Text(entry.title).font(.title3.weight(.medium)).lineLimit(3).multilineTextAlignment(
            .center)
          Text(entry.url).font(.footnote).foregroundStyle(look.sub).lineLimit(3).textSelection(
            .enabled)
          let previous = browser.previousPage(id)
          if previous != nil {
            Text("Sync found two different addresses for this tab.").font(.footnote)
              .foregroundStyle(
                look.sub)
          }
          Button("Open page") { browser.select(id, keepingPair: true) }.buttonStyle(.borderedProminent)
          if let previous {
            Button("Return to previous page") { browser.select(previous) }
          }
        }.padding(24)
      }
    }
    .modifier(PaneDrop(browser: browser, id: id))
    .simultaneousGesture(
      TapGesture().onEnded {
        if browser.selected != id && page != nil { browser.select(id, keepingPair: true) }
        if browser.question == nil { page?.dialogsLeft = 3 }
      })
  }
}

private struct PaneGroup: View {
  let browser: Browsing
  let keys: [String]
  @Environment(\.look) private var look
  @State private var initial: Layout?
  @GestureState private var dragging: CGFloat?

  private func pane(_ key: String) -> some View {
    let frame = RoundedRectangle(cornerRadius: keys.count == 2 ? 11 : 0, style: .continuous)
    return PageView(browser: browser, id: key).clipShape(frame)
      .overlay {
        if keys.count == 2 {
          frame.stroke(
            browser.selected == key ? look.accent : look.edge,
            lineWidth: browser.selected == key ? 1.6 : 0.6
          ).allowsHitTesting(false)
        }
      }
  }

  private func resize(_ layout: Layout, by translation: CGFloat, range: CGFloat) -> CGFloat {
    let old = CGFloat(layout.pairDivider?.firstPercent ?? 50) * 0.01
    return min(max(old + translation / max(1, range), 0.16), 0.84)
  }

  private func handle(_ split: Layout, line: Region, range: CGFloat) -> some View {
    let stacked = line.vertical
    return Capsule().fill(look.sub.opacity(0.47))
      .frame(width: stacked ? 36 : 4, height: stacked ? 4 : 36)
      .frame(width: stacked ? 64 : 32, height: stacked ? 32 : 64)
      .contentShape(Rectangle())
      .gesture(
        DragGesture(coordinateSpace: .global)
          .onChanged { _ in if initial == nil { initial = split } }
          .updating($dragging) { event, value, _ in
            value = stacked ? event.translation.height : event.translation.width
          }
          .onEnded { event in
            let layout = initial ?? split
            initial = nil
            guard let line = layout.pairDivider else { return }
            let delta = stacked ? event.translation.height : event.translation.width
            let amount = UInt8((resize(layout, by: delta, range: range) * 100).rounded())
            guard amount != line.firstPercent else { return }
            browser.write { core in
              try core.setDivider(
                grid: layout.gridId, expected: layout.revision, divider: line.id, percent: amount,
                stacked: line.vertical)
            }
          }
      )
      .accessibilityLabel("Resize split")
      .accessibilityAdjustableAction { increment in
        let percent = UInt8(
          clamping: min(90, max(10, Int(line.firstPercent) + (increment == .increment ? 5 : -5))))
        let layout = split
        browser.write {
          try $0.setDivider(
            grid: layout.gridId, expected: layout.revision, divider: line.id, percent: percent,
            stacked: line.vertical)
        }
      }
  }

  var body: some View {
    GeometryReader { area in
      let split = browser.layout
      let line = browser.visibleDivider
      let stacked = keys.count == 2 && split?.pair.vertical == true
      let extent = max(0, (stacked ? area.size.height : area.size.width) - 9)
      let share = (initial ?? split).map { resize($0, by: dragging ?? 0, range: extent) } ?? 0.5
      let span = extent * (line == nil ? 0.5 : share)
      // Keep each web view in the same ForEach when a split changes, the
      // iPad narrows or the other pane disappears during native video.
      let layout =
        stacked ? AnyLayout(VStackLayout(spacing: 9)) : AnyLayout(HStackLayout(spacing: 9))
      ZStack(alignment: .topLeading) {
        layout {
          ForEach(keys, id: \.self) { key in
            let length: CGFloat? =
              keys.count == 2 ? (key == keys.first ? span : extent - span) : nil
            pane(key).frame(
              width: stacked ? area.size.width : length,
              height: stacked ? length : area.size.height)
          }
        }
        if let split, let line {
          handle(split, line: line, range: extent)
            .position(
              x: stacked ? area.size.width * 0.5 : span + 4.5,
              y: stacked ? span + 4.5 : area.size.height * 0.5
            )
            .onDisappear { initial = nil }
        }
      }
      .onChange(of: dragging == nil) { _, ended in if ended { initial = nil } }
    }
  }
}

private struct CanvasView: View {
  let browser: Browsing
  @Environment(\.look) private var look

  var body: some View {
    let keys = browser.panes
    ZStack {
      if keys.isEmpty {
        Landing(browser: browser)
      } else {
        PaneGroup(browser: browser, keys: keys)
      }
    }
    .overlay(alignment: .topTrailing) {
      if let layout = browser.layout, layout.panes.count > keys.count {
        Menu {
          ForEach(layout.panes, id: \.id) { pane in
            if let row = browser.side.item(pane.tab) {
              Button(row.title) { browser.select(row.id) }
            }
          }
        } label: {
          Image(systemName: "rectangle.split.2x1").foregroundStyle(look.ink)
            .frame(width: 44, height: 44).background(.regularMaterial, in: Circle())
        }.padding(10).accessibilityLabel("Choose a pane")
      }
    }
    .clipShape(RoundedRectangle(cornerRadius: browser.docked ? 12 : 0, style: .continuous))
  }
}

private struct IncomingPreview: View {
  let browser: Browsing
  let page: BrowserPage
  @Environment(\.look) private var look
  @Environment(\.scenePhase) private var phase

  var body: some View {
    VStack(spacing: 0) {
      HStack {
        SymbolButton("Dismiss Preview", "xmark") {
          browser.dismissPreview(foreground: phase == .active)
        }
        if page.back { SymbolButton("Back", "chevron.left") { page.driver?.back() } }
        VStack(alignment: .leading, spacing: 3) {
          Text(page.url.hasPrefix("http://") ? "Preview · HTTP" : "Preview").font(.caption)
            .foregroundStyle(look.sub)
          Text(webAddress(url: page.url)?.host ?? "").font(.body).lineLimit(1).truncationMode(.head)
        }
        Spacer()
        Button("Keep") { browser.dismissPreview(keep: true, foreground: phase == .active) }
          .disabled(!page.canReopen).padding(.trailing, 14)
      }.frame(minHeight: 56)
      if let failure = page.failure {
        ContentUnavailableView(failure, systemImage: "exclamationmark.triangle")
      } else {
        ZStack {
          WebSurface(page: page, browser: browser).id(page.key)
            .accessibilityHidden(page.stopped != nil)
          if let address = page.stopped {
            StoppedPage(page: page, address: address) { browser.leaveStopped(page) }
              .background(look.wash)
          }
        }
      }
    }.frame(maxWidth: .infinity, maxHeight: .infinity).background(look.wash)
  }
}

struct BrowserWindow: View {
  @Bindable var browser: Browsing
  let pair: (URL) -> Void
  let connected: (Session) -> Void
  let lab: () -> Void
  @Environment(\.look) private var look
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @GestureState private var pull: CGFloat = 0

  private var trailing: Bool { browser.prefs.rightSide }
  private var direction: CGFloat { trailing ? -1 : 1 }
  private var edge: Alignment { trailing ? .trailing : .leading }

  private func drag(_ width: CGFloat) -> some Gesture {
    DragGesture(minimumDistance: 6, coordinateSpace: .global)
      .updating($pull) { event, value, _ in
        value = event.translation.width * direction
      }.onEnded { event in
        let travel = event.predictedEndTranslation.width * direction
        browser.reveal = (browser.reveal ? width : 0) + travel > width * 0.45
      }
  }

  private func grip(_ width: CGFloat) -> some View {
    Button {
      browser.reveal.toggle()
    } label: {
      Capsule().fill(.primary.opacity(0.36)).frame(width: 4, height: 39)
        .padding(4).background(.thinMaterial, in: Capsule())
        .frame(width: 24, height: 100).contentShape(Rectangle())
    }.buttonStyle(.plain)
      .accessibilityLabel("Show sidebar")
      .simultaneousGesture(drag(width))
  }

  @ViewBuilder private func surface(_ size: CGSize) -> some View {
    let dock = browser.docked
    let width: CGFloat = dock ? 268 : min(350, size.width * 0.87)
    let fraction = max(0, min(1, (browser.reveal ? 1 : 0) + pull / max(1, width)))
    ZStack(alignment: edge) {
      CanvasView(browser: browser)
        .padding(dock ? 8 : 0).padding(trailing ? .trailing : .leading, dock ? width : 0)
        .accessibilityHidden(browser.reveal && !dock)
      if dock {
        SidebarView(browser: browser).frame(width: width)
      } else {
        grip(width).opacity(1 - fraction)
        if fraction > 0 {
          Color.black.opacity(0.27 * fraction).ignoresSafeArea()
            .onTapGesture { browser.reveal = false }.gesture(drag(width))
            .modifier(RevealDropArea(browser: browser))
        }
        SidebarView(browser: browser, settled: pull == 0).frame(width: width)
          .clipShape(RoundedRectangle(cornerRadius: 21, style: .continuous))
          .shadow(color: .black.opacity(0.18), radius: 21, y: 9)
          .offset(x: direction * (8 - (1 - fraction) * (width + 12)))
          .padding(.vertical, 8).accessibilityHidden(fraction == 0)
          .allowsHitTesting(browser.reveal)
      }
    }.clipped().animation(reduceMotion ? nil : .snappy(duration: 0.22), value: browser.reveal)
  }

  var body: some View {
    ZStack {
      look.wash.ignoresSafeArea()
      GeometryReader { area in
        surface(area.size)
          .onChange(of: area.size.width, initial: true) { _, width in
            browser.wide = width >= 700
            if browser.docked { browser.reveal = false }
          }
      }
      .allowsHitTesting(
        browser.question == nil && browser.upload == nil && browser.capture.prompt == nil
      )
      .accessibilityHidden(
        browser.question != nil || browser.upload != nil || browser.preview != nil
          || browser.capture.prompt != nil
          || (browser.download != nil && browser.download?.phase != .receiving)
      )
      // WebKit compiles the lists from here on, before a page needs them.
      Color.clear.frame(width: 0, height: 0).accessibilityHidden(true)
        .task { await browser.startFilters() }
        .alert("Hide cookie notices?", isPresented: $browser.askAboutCookies) {
          Button("Hide notices") { browser.answerCookies(hide: true) }
          Button("Not now", role: .cancel) { browser.answerCookies(hide: false) }
        } message: {
          Text(
            "Mellow Next can hide the cookie notices that sites show. It doesn’t answer them, and a few sites stop working without an answer. You can change this in Lists and rules."
          )
        }
      if browser.capture.busy { CaptureView(browser: browser) }
      if let upload = browser.upload {
        UploadView(browser: browser, request: upload).id(upload.id)
      }
      if let question = browser.question {
        SiteQuestionView(browser: browser, question: question).id(question.id)
      }
      if let file = browser.download {
        DownloadView(browser: browser, file: file).id(file.id)
      }
      if let preview = browser.preview { IncomingPreview(browser: browser, page: preview) }
    }
    .task(id: browser.dataStore) { await browser.clearOldWebKitStores() }
    .sheet(item: $browser.sheet) { panel in
      BrowserPanels(browser: browser, panel: panel, pair: pair, connected: connected, lab: lab)
        .trackInput(in: browser)
    }
    .alert(
      "Mellow Next",
      isPresented: Binding(
        get: { browser.message != nil }, set: { if !$0 { browser.message = nil } })
    ) {
      Button("OK") { browser.message = nil }
    } message: {
      Text(browser.message ?? "")
    }
  }
}
