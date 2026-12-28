import SwiftUI

struct PasswordView: View {
  let access: SpaceAccess
  @Bindable var request: PasswordRequest
  @FocusState private var focused: Bool
  @Environment(\.look) private var look

  private var confirming: Bool {
    request.entry == nil && (request.first != nil || request.ticket != nil)
  }

  private func submit() {
    guard request.ticket == nil else { return }
    Task { await access.submit(request) }
  }

  var body: some View {
    let prompt = request.entry != nil ? "Password" : confirming ? "Repeat password" : "New password"
    let heading =
      request.entry.map { "Unlock \($0.label)" }
      ?? (confirming ? "Confirm password" : "Set password")
    let busy = request.ticket != nil
    ViewThatFits(in: .vertical) {
      form(heading, prompt: prompt, busy: busy)
      ScrollView { form(heading, prompt: prompt, busy: busy) }
    }
    .padding(22)
    .frame(maxWidth: 410)
    .background(look.card, in: RoundedRectangle(cornerRadius: 22))
    .shadow(color: .black.opacity(0.13), radius: 16, y: 7)
    .padding(16)
    .privacySensitive()
    .onAppear { focused = true }
    .onChange(of: busy) { _, working in if !working { focused = true } }
  }

  private func form(_ heading: String, prompt: String, busy: Bool) -> some View {
    VStack(alignment: .leading, spacing: 16) {
      Label(heading, systemImage: "lock").font(.title3.bold())
      if request.entry == nil {
        Text(
          confirming
            ? "Enter the same password again. You’ll need it on each device. If you forget it, the Space can’t be unlocked."
            : "Use a unique test password of 15 to 256 characters. There’s no password reset. The password protects this Space’s records in Mellow Next. Your device protects saved site data."
        )
        .foregroundStyle(look.sub).font(.subheadline)
      }
      SecureField(prompt, text: $request.password)
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
        .focused($focused)
        .onSubmit(submit)
        .disabled(busy)
        .padding(12)
        .background(look.field, in: RoundedRectangle(cornerRadius: 11))
        .overlay(RoundedRectangle(cornerRadius: 11).stroke(look.accent, lineWidth: 1))
      if confirming {
        VStack(alignment: .leading, spacing: 6) {
          Toggle("Keep site data after locking", isOn: $request.rememberSites)
            .disabled(busy)
          Text(
            "Applies only on this device. The Space password doesn’t encrypt saved site data."
          )
          .foregroundStyle(look.sub).font(.footnote)
        }
      }
      if let error = request.error { Text(error).font(.subheadline).foregroundStyle(.red) }
      Text(
        "If no tab from this Space is visible for five minutes, it locks. Leaving Mellow Next can lock it sooner. Locking discards unsaved edits."
      )
      .font(.footnote).foregroundStyle(look.sub)
      HStack(spacing: 16) {
        Spacer()
        Button("Cancel") { access.cancel() }
        if busy {
          ProgressView()
        } else {
          Button(
            request.entry != nil ? "Unlock" : confirming ? "Create Space" : "Continue",
            action: submit
          )
          .buttonStyle(.borderedProminent)
        }
      }
    }.foregroundStyle(look.ink)
  }
}

struct AccessControls: View {
  let browser: Browsing

  var body: some View {
    if let access = browser.access {
      let shown = Set(access.spaces.map(\.id))
      ForEach(browser.session.isolatedSpaces().filter { !shown.contains($0.id) }, id: \.id) {
        item in
        Button(item.label, systemImage: "cube") { access.open(item.id, title: "", from: browser) }
      }
      ForEach(browser.session.protectedSpaces().filter { !shown.contains($0.id) }, id: \.id) {
        item in
        Button(item.label, systemImage: "lock") {
          browser.sheet = nil
          access.start(item)
        }
      }
      Button("New isolated Space", systemImage: "cube") { browser.sheet = .createIsolated }
    } else if let window = browser.linkAccess {
      Button("Back to Spaces", systemImage: "square.stack.3d.up") { window.main(from: browser) }
      Button("Lock Space", systemImage: "lock") { window.lock(browser) }
        .keyboardShortcut("l", modifiers: [.command, .shift])
    }
  }
}

extension View {
  @MainActor @ViewBuilder func trackInput(in browser: Browsing) -> some View {
    if browser.protectedSpace {
      self.privacySensitive()
        .simultaneousGesture(DragGesture(minimumDistance: 0).onChanged { _ in browser.input() })
        .onKeyPress { _ in
          browser.input()
          return .ignored
        }
    } else {
      self
    }
  }
}
