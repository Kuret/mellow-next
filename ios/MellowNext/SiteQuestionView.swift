import SwiftUI

struct SiteQuestionView: View {
  let browser: Browsing
  let question: SiteQuestion
  @Environment(\.look) private var look
  @State private var reply: String
  @State private var ready = false
  @FocusState private var focused: Bool

  init(browser: Browsing, question: SiteQuestion) {
    self.browser = browser
    self.question = question
    _reply = State(initialValue: question.text.initial)
  }

  private func send() {
    if ready && question.valid(reply) { browser.answer(question, value: reply) }
  }

  private func dismiss() {
    browser.answer(question, value: nil)
  }

  var body: some View {
    ZStack {
      Color.black.opacity(0.35).ignoresSafeArea().onTapGesture { dismiss() }
        .accessibilityHidden(true)
      ViewThatFits(in: .vertical) {
        content
        ScrollView { content }
      }
      .background(look.card, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
      .shadow(color: .black.opacity(0.19), radius: 24, y: 7)
      .frame(maxWidth: 430)
      .padding(16)
    }
    .accessibilityAddTraits(.isModal)
    .accessibilityAction(.escape, dismiss)
    .task {
      focused = question.kind == .prompt
      do {
        try await Task.sleep(for: .milliseconds(250))
        ready = true
        try await Task.sleep(for: .seconds(90))
        dismiss()
      } catch {}
    }
    .onDisappear(perform: dismiss)
  }

  private var content: some View {
    VStack(alignment: .leading, spacing: 14) {
      VStack(alignment: .leading, spacing: 5) {
        Text("Website message").font(.footnote.weight(.medium)).foregroundStyle(look.accent)
        Text(verbatim: question.text.origin).font(.headline).fixedSize(
          horizontal: false, vertical: true
        )
        .accessibilityAddTraits(.isHeader)
      }
      Divider()
      Text(verbatim: question.text.message)
        .font(.body).fixedSize(horizontal: false, vertical: true)
      if question.kind == .prompt {
        TextField("Your reply", text: $reply)
          .textFieldStyle(.roundedBorder)
          .textInputAutocapitalization(.never).autocorrectionDisabled().focused($focused)
          .submitLabel(.done).onSubmit { send() }.privacySensitive()
        if !question.valid(reply) {
          Text("Use one line of up to 4,096 bytes.").font(.footnote).foregroundStyle(.red)
        }
      }
      HStack(spacing: 18) {
        Spacer()
        if question.kind != .alert {
          Button("Cancel", role: .cancel, action: dismiss).buttonStyle(.bordered)
            .keyboardShortcut(.cancelAction)
        }
        Button("OK", action: send).buttonStyle(.borderedProminent)
          .disabled(!ready || !question.valid(reply))
      }
    }
    .foregroundStyle(look.ink)
    .frame(maxWidth: .infinity, alignment: .leading)
    .padding(20)
  }
}
