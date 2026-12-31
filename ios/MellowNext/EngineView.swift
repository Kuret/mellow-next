import SwiftUI
import WebKit

struct EngineView: View {
  let session: Session
  let tabs: [LoadedPane]
  @Binding var pageIDs: [String: String]
  let swap: (() -> Void)?
  @Environment(\.horizontalSizeClass) private var width
  @State private var selected = ""
  @State private var test = UUID()
  @State private var isolated = false

  var body: some View {
    VStack {
      HStack {
        Text("WebKit").font(.headline)
        Spacer()
        if let swap { Button("Swap panes", action: swap) }
        Button("Reload") { test = UUID() }
      }
      .padding(.horizontal)
      Picker("Space", selection: $isolated) {
        Text("Ordinary").tag(false)
        Text("Isolated").tag(true)
      }
      .pickerStyle(.segmented)
      .padding(.horizontal)
      if tabs.count > 1 && width == .compact {
        Picker(
          "Pane",
          selection: Binding(
            get: { tabs.first(where: { $0.id == selected })?.id ?? tabs.first?.id ?? "" },
            set: { selected = $0 }
          )
        ) {
          ForEach(tabs, id: \.id) { tab in Text(tab.title).tag(tab.id) }
        }
        .pickerStyle(.segmented)
        .padding(.horizontal)
      }
      HStack(spacing: 1) {
        if tabs.isEmpty {
          TestPage(session: session, isolated: isolated)
        } else {
          ForEach(tabs, id: \.id) { tab in
            let hidden =
              width == .compact
              && tab.id != (tabs.first(where: { $0.id == selected }) ?? tabs[0]).id
            VStack {
              Text(tab.title).lineLimit(1).font(.subheadline)
              if tab.localCopy {
                Text("Copy your text before leaving this page.").font(.caption)
              } else if tab.row.requested != "Inherit" && tab.row.requested != "WebKit" {
                Text("\(tab.row.requested) requested · WebKit running").font(.caption)
              }
              TestPage(session: session, isolated: isolated) { pageIDs[tab.id] = $0 }
            }
            .frame(maxWidth: .infinity)
            .frame(width: hidden ? 0 : nil)
            .clipped()
            .allowsHitTesting(!hidden)
            .accessibilityHidden(hidden)
          }
        }
      }
      .id(test.uuidString + String(isolated))
    }
    .padding(.top)
  }
}

private struct TestPage: UIViewRepresentable {
  let session: Session
  let isolated: Bool
  var onOpen: (String) -> Void = { _ in }

  private static let rules = """
    [
      {"trigger":{"url-filter":".*/ads/.*"},"action":{"type":"block"}},
      {"trigger":{"url-filter":".*"},"action":{"type":"css-display-none","selector":".ad-banner"}}
    ]
    """

  @MainActor
  final class Coordinator: NSObject, WKNavigationDelegate {
    var active = true
    var allowed: URL?

    func webView(
      _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
      decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
    ) {
      let url = navigationAction.request.url
      decisionHandler(url == allowed || url?.absoluteString == "about:blank" ? .allow : .cancel)
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
      if active {
        webView.loadHTMLString("<p>Renderer stopped. Reload to try again.</p>", baseURL: nil)
      }
    }
  }

  func makeCoordinator() -> Coordinator { Coordinator() }

  func makeUIView(context: Context) -> WKWebView {
    let config = WKWebViewConfiguration()
    let store =
      isolated ? "FF6112A5-97AD-4DB0-8A89-346EF89E5B6E" : "1C3AE352-D492-4663-A202-26100EDE38F0"
    config.websiteDataStore = WKWebsiteDataStore(forIdentifier: UUID(uuidString: store)!)
    config.allowsInlineMediaPlayback = true
    config.mediaTypesRequiringUserActionForPlayback = []
    let web = WKWebView(frame: .zero, configuration: config)
    let coordinator = context.coordinator
    web.navigationDelegate = coordinator
    web.uiDelegate = BlockCapture.shared
    WKContentRuleListStore.default().compileContentRuleList(
      forIdentifier: "MellowProbe", encodedContentRuleList: Self.rules
    ) { [weak web, weak coordinator] rules, _ in
      guard let web, let coordinator, coordinator.active else { return }
      guard let rules, let page = try? session.page(isolated: isolated),
        let url = URL(string: page.url)
      else {
        web.loadHTMLString("<p>Could not prepare filtering. Reload to try again.</p>", baseURL: nil)
        return
      }
      web.configuration.userContentController.add(rules)
      onOpen(page.id)
      coordinator.allowed = url
      web.load(URLRequest(url: url))
    }
    return web
  }

  func updateUIView(_ webView: WKWebView, context: Context) {}

  static func dismantleUIView(_ webView: WKWebView, coordinator: Coordinator) {
    coordinator.active = false
    webView.navigationDelegate = nil
    webView.stopLoading()
    webView.pauseAllMediaPlayback()
    webView.configuration.userContentController.removeAllContentRuleLists()
    webView.isHidden = true
  }
}
