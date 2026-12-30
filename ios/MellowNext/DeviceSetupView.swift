import SwiftUI
import UIKit
import UniformTypeIdentifiers

@MainActor
struct DeviceSetupView: View {
  let browser: Browsing
  let connected: (Session) -> Void
  let backup: Bool
  let changeServer: Bool
  @State private var opened = false
  @State private var flow: DeviceSetup
  @State private var value = ""
  @State private var notice: String?
  @State private var scanning = false
  @State private var asking = false
  @State private var submitting = false
  @Environment(\.scenePhase) private var phase
  @Environment(\.look) private var look

  init(
    browser: Browsing, backup: Bool = false, changeServer: Bool = false,
    connected: @escaping (Session) -> Void
  ) {
    self.changeServer = changeServer
    self.backup = backup
    self.browser = browser
    self.connected = connected
    _flow = State(initialValue: DeviceSetup(session: browser.session))
  }

  private func requestCamera() {
    guard !asking, !submitting, flow.canScan else { return }
    notice = nil
    asking = true
    Task {
      defer { asking = false }
      let granted = await LinkScanner.permission()
      guard browser.sheet == .sync, flow.canScan else { return }
      if granted && phase != .background {
        scanning = true
      } else {
        notice = "Camera unavailable. Paste the code instead."
      }
    }
  }

  private func scanned(_ text: String?) {
    guard scanning else { return }
    scanning = false
    guard phase == .active, browser.sheet == .sync, flow.canScan else { return }
    if let text {
      value = text
      advance()
    } else {
      notice = "Camera unavailable. Paste the code instead."
    }
  }

  private var waiting: DeviceLink? {
    guard opened, !scanning, !submitting, phase == .active,
      browser.sheet == .sync, !browser.side.locked
    else { return nil }
    return flow.waiting
  }

  private func advance(cancel: Bool = false, server: Bool = false) {
    guard !submitting else { return }
    guard browser.side.paired || !browser.hasLocalEdits else {
      notice = "Save your edits and close recovery copies before linking this device."
      return
    }
    let code = value
    let changing = flow.page?.step == .serverReview
    value.removeAll()
    notice = nil
    submitting = true
    Task {
      defer { submitting = false }
      if !cancel, !browser.side.paired, !(await browser.readyToSwitch()) {
        notice = "Finish downloads, save your edits and close recovery copies before connecting."
        return
      }
      guard phase == .active, browser.sheet == .sync else { return }
      switch await flow.submit(code, cancel: cancel, changeServer: server) {
      case .update: break
      case .dismissed:
        if browser.sheet == .sync { browser.sheet = nil }
      case .connected(let next):
        browser.sheet = nil
        if let next {
          connected(next)
        } else {
          browser.message = changing ? "Server key updated." : "Device connected."
        }
      }
    }
  }

  private func copyCode() {
    guard let code = flow.invitation() else {
      notice = "Couldn’t copy the code."
      return
    }
    UIPasteboard.general.setItems(
      [[UTType.utf8PlainText.identifier: code]],
      options: [.localOnly: true, .expirationDate: Date(timeIntervalSinceNow: 120)])
    notice = "Code copied."
  }

  @ViewBuilder private func field(_ page: DeviceLink) -> some View {
    if flow.acceptsCode {
      let approving = page.step == .approve
      Section {
        SecureField(
          approving
            ? "Verification digits"
            : (page.step == .serverEntry
              ? "Server key change code" : "Setup, link or recovery code"), text: $value
        )
        .autocorrectionDisabled().textInputAutocapitalization(.never)
        .keyboardType(approving ? .numberPad : .asciiCapable)
        .submitLabel(.done).onSubmit { advance() }
        .onChange(of: value) { _, text in
          if text.utf8.count > 768 {
            value = ""
            notice = "That code is too long."
          }
        }
        if !approving {
          Button(action: requestCamera) { Label("Scan code", systemImage: "qrcode.viewfinder") }
            .disabled(asking || scanning)
        }
        PasteButton(payloadType: String.self) { items in
          if let text = items.first, text.utf8.count <= 768 {
            value = text.trimmingCharacters(in: .whitespacesAndNewlines)
            notice = nil
          } else {
            notice = "Copy the code first."
          }
        }
      }
    }
  }

  @ViewBuilder private func offer(_ page: DeviceLink) -> some View {
    if page.step == .share || page.step == .backupCode {
      let recovery = page.step == .backupCode
      Section {
        if let data = flow.image(), let image = UIImage(data: data) {
          Image(uiImage: image).interpolation(.none).resizable().scaledToFit()
            .frame(maxWidth: 235, maxHeight: 235).frame(maxWidth: .infinity)
            .accessibilityLabel(recovery ? "Private recovery code" : "Private link code")
        }
        Button(recovery ? "Copy recovery code" : "Copy link code") { copyCode() }
      }
    }
    if page.step == .verify, let digits = flow.verification() {
      Text(verbatim: digits).font(.title.monospaced().weight(.medium))
        .tracking(3).foregroundStyle(look.accent).frame(maxWidth: .infinity)
        .padding(.vertical, 12).accessibilityLabel(digits.map(String.init).joined(separator: " "))
    }
  }

  @ViewBuilder private func panel(_ page: DeviceLink) -> some View {
    Form {
      Section {
        if !page.endpoint.isEmpty {
          Label {
            Text(verbatim: page.endpoint).font(.callout.monospaced())
              .fixedSize(horizontal: false, vertical: true)
          } icon: {
            Image(systemName: "network")
          }
        }
        Text(page.detail).foregroundStyle(look.sub)
      }
      field(page)
      offer(page)
      Section {
        if let error = flow.failure { Text(error).foregroundStyle(.red) }
        if let notice { Text(notice).foregroundStyle(look.sub) }
        Button {
          advance()
        } label: {
          HStack {
            if submitting { ProgressView() }
            Text(page.primary).fontWeight(.semibold)
          }.frame(maxWidth: .infinity)
        }.buttonStyle(.borderedProminent).controlSize(.large)
          .disabled(flow.acceptsCode && value.isEmpty)
        if page.canChangeServer {
          Button("Update server key") { advance(server: true) }
        }
        if flow.canCancel {
          Button(
            page.step == .first || page.step == .review || page.step == .restore
              ? "Use a different code"
              : (page.step == .beforeBackup || page.step == .serverEntry
                || page.step == .serverReview ? "Cancel" : "Cancel link")
          ) {
            advance(cancel: true)
          }
        }
      }
    }
    .navigationTitle(page.title).navigationBarTitleDisplayMode(.inline)
    .scrollContentBackground(.hidden).background(look.wash)
    .interactiveDismissDisabled(submitting).navigationBarBackButtonHidden(submitting).disabled(
      submitting)
  }

  var body: some View {
    Group {
      if phase != .active {
        look.wash.ignoresSafeArea()
      } else if (backup && flow.page?.step == .linked)
        || (changeServer && !opened && flow.page?.canChangeServer == true)
      {
        if let message = flow.failure { Text(message) } else { ProgressView() }
      } else if let page = flow.page, page.step != .unavailable {
        panel(page)
      } else {
        Text(flow.failure ?? "Couldn’t open device setup.")
      }
    }
    .privacySensitive()
    .task {
      guard !opened else { return }
      if backup && flow.page?.step == .linked { _ = await flow.submit(backup: true) }
      if changeServer && flow.page?.canChangeServer == true {
        _ = await flow.submit(changeServer: true)
      }
      opened = true
    }
    .task(id: waiting) {
      guard let expected = waiting, await flow.waitForPeer(expected),
        !Task.isCancelled, waiting == expected
      else { return }
      advance()
    }
    .onDisappear { value.removeAll() }
    .onChange(of: phase) { _, state in
      if state != .active { scanning = false }
    }
    .fullScreenCover(isPresented: $scanning) {
      NavigationStack {
        LinkScanner(serverChange: flow.page?.step == .serverEntry, complete: scanned)
          .navigationTitle("Scan a Mellow Next code")
          .navigationBarTitleDisplayMode(.inline)
          .toolbar {
            ToolbarItem(placement: .cancellationAction) {
              Button("Cancel") { scanning = false }
            }
          }
      }
    }
  }
}
@MainActor
struct LinkedDevicesView: View {
  @State private var flow: LinkedDevices
  @State private var target: SyncDevice?
  @Environment(\.scenePhase) private var phase

  init(session: Session) {
    _flow = State(initialValue: LinkedDevices(session: session))
  }

  var body: some View {
    List {
      if let notice = flow.notice { Text(notice).font(.callout) }
      if let problem = flow.errorText { Text(problem).foregroundStyle(.red) }
      if phase == .active {
        ForEach(flow.peers, id: \.id) { peer in
          HStack(spacing: 15) {
            VStack(alignment: .leading, spacing: 4) {
              Text(peer.title).font(.headline)
              Text(peer.detail).font(.subheadline).foregroundStyle(.secondary)
            }
            .accessibilityElement(children: .combine)
            Spacer()
            if !peer.current {
              Button("Remove", role: .destructive) { target = peer }
                .buttonStyle(.borderless)
                .accessibilityLabel("Remove \(peer.title)")
            }
          }
          .padding(.vertical, 4)
        }
      }
      Button("Refresh", systemImage: "arrow.clockwise") {
        Task { await flow.load() }
      }
    }
    .privacySensitive()
    .navigationTitle("Linked devices")
    .navigationBarTitleDisplayMode(.inline)
    .disabled(flow.busy || phase != .active)
    .interactiveDismissDisabled(flow.busy)
    .overlay { if flow.busy { ProgressView() } }
    .task { await flow.load() }
    .onChange(of: phase) { _, next in if next != .active { target = nil } }
    .alert(
      "Remove \(target?.title ?? "device")?",
      isPresented: Binding(get: { target != nil }, set: { if !$0 { target = nil } }),
      presenting: target
    ) { peer in
      Button("Cancel", role: .cancel) {}
      Button(peer.recovery ? "Remove recovery code" : "Remove device", role: .destructive) {
        guard phase == .active else { return }
        Task { await flow.load(removing: peer) }
      }
    } message: { peer in
      Text(peer.confirmation)
    }
  }
}
