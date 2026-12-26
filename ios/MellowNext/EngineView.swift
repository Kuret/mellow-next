import SwiftUI
import WebKit

struct EngineView: View {
  let session: Session
  @State private var test = UUID()
  @State private var isolated = false

  var body: some View {
    VStack {
      HStack {
        Text("WebKit").font(.headline)
        Spacer()
        Button("Reload") { test = UUID() }
      }
      .padding(.horizontal)
      Picker("Space", selection: $isolated) {
        Text("Ordinary").tag(false)
        Text("Isolated").tag(true)
      }
      .pickerStyle(.segmented)
      .padding(.horizontal)
      TestPage(session: session, isolated: isolated)
        .id(test.uuidString + String(isolated))
    }
    .padding(.top)
  }
}

private struct TestPage: UIViewRepresentable {
  let session: Session
  let isolated: Bool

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
      decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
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
