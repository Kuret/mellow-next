import AVFoundation
import SwiftUI

extension CaptureInput {
  fileprivate var symbol: String { self == .microphone ? "mic.fill" : "video.fill" }
  fileprivate var name: String {
    switch self {
    case .camera: "Camera"
    case .microphone: "Microphone"
    case .both: "Camera and microphone"
    }
  }
}

struct CaptureSetup: View {
  let browser: Browsing
  let site: CapturePage
  @Environment(\.scenePhase) private var phase
  @State private var waiting = false

  @ViewBuilder private func access(to kind: AVMediaType, label: String) -> some View {
    switch AVCaptureDevice.authorizationStatus(for: kind) {
    case .notDetermined:
      Button(label) {
        guard !waiting, phase == .active, browser.sheet == .protections,
          let page = browser.active, CapturePage(page, in: browser) == site
        else { return }
        waiting = true
        // This is only app access. Returning from the iOS alert never
        // arms a review or approves a pending site request.
        Task { @MainActor in
          _ = await AVCaptureDevice.requestAccess(for: kind)
          waiting = false
        }
      }.disabled(waiting)
    case .authorized:
      EmptyView()
    default:
      Text(
        kind == .video
          ? "Camera access is off in the Settings app."
          : "Microphone access is off in the Settings app."
      )
      .foregroundStyle(.secondary)
    }
  }

  var body: some View {
    Section {
      access(to: .video, label: "Enable camera for Mellow Next…")
      access(to: .audio, label: "Enable microphone for Mellow Next…")
      ForEach(CaptureInput.allCases, id: \.self) { devices in
        if devices.authorized {
          Button(
            devices == .both ? "Review both" : "Review \(devices.name.lowercased())",
            systemImage: devices.symbol
          ) {
            guard phase == .active, !waiting, devices.authorized else { return }
            browser.capture.listen(in: browser, for: site, devices: devices)
          }.disabled(waiting)
        }
      }
    } header: {
      Text("Camera and microphone")
    } footer: {
      Text(
        "Allowing the camera or microphone for Mellow Next still leaves websites blocked. Choose what to review, then tap the site’s camera or microphone button within a minute."
      )
    }
  }
}

private struct CaptureDialog: View {
  let browser: Browsing
  let question: CapturePrompt
  @Environment(\.look) private var look
  @State private var ready = false

  private func answer(_ allow: Bool) {
    browser.capture.answer(question, in: browser, approve: allow && ready)
  }

  private var content: some View {
    let candidate = question.candidate
    return VStack(alignment: .leading, spacing: 16) {
      Label(
        "Allow \(candidate.devices.name.lowercased()) access?",
        systemImage: candidate.devices.symbol
      )
      .font(.headline).accessibilityAddTraits(.isHeader)
      Text(verbatim: candidate.page.origin).font(.body.weight(.medium))
        .fixedSize(horizontal: false, vertical: true).environment(\.layoutDirection, .leftToRight)
      Text(
        "This site can use the requested devices in this tab until you stop access, switch tabs or leave the page."
      )
      Button {
        answer(false)
      } label: {
        Text("Block").frame(maxWidth: .infinity)
      }
      .buttonStyle(.bordered)
      Button {
        answer(true)
      } label: {
        Text("Allow for this tab").frame(maxWidth: .infinity)
      }
      .buttonStyle(.borderedProminent).disabled(!ready)
    }.padding(20)
  }

  var body: some View {
    ZStack {
      Color.black.opacity(0.35).ignoresSafeArea().onTapGesture { answer(false) }
        .accessibilityHidden(true)
      ViewThatFits(in: .vertical) {
        content
        ScrollView { content }
      }
      .background(look.card, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
      .shadow(color: .black.opacity(0.19), radius: 21, y: 7)
      .frame(maxWidth: 430).padding(16)
    }
    .accessibilityAddTraits(.isModal)
    .accessibilityAction(.escape) { answer(false) }
    .task {
      do {
        try await Task.sleep(for: .milliseconds(400))
        ready = true
        try await Task.sleep(until: question.until, clock: .continuous)
        answer(false)
      } catch {}
    }
    .onDisappear { answer(false) }
  }
}

private struct CaptureStop: View {
  let browser: Browsing
  let grant: CaptureGrant
  @State private var slow = false
  @State private var confirm = false

  private var label: String {
    if slow { return "Unload page…" }
    if grant.stopping { return "Stopping access…" }
    return "Stop \((grant.recording ?? grant.devices).name.lowercased()) access"
  }

  var body: some View {
    Button(label, systemImage: grant.devices.symbol) {
      if slow { confirm = true } else { browser.capture.stop(grant) }
    }
    .tint(.orange)
    .disabled(grant.stopping && !slow)
    .task(id: grant.stopping) {
      guard grant.stopping else { return }
      do {
        try await Task.sleep(for: .seconds(3))
        slow = true
      } catch {}
    }
    .alert("WebKit hasn’t confirmed that access stopped.", isPresented: $confirm) {
      Button("Unload page", role: .destructive) { browser.unloadCapture(grant) }
      Button("Cancel", role: .cancel) {}
    } message: {
      Text(
        "Unloading this page discards unsaved changes and cancels its downloads. The shared tab stays in the sidebar."
      )
    }
  }
}

struct CaptureView: View {
  let browser: Browsing
  var body: some View {
    if let question = browser.capture.prompt {
      CaptureDialog(browser: browser, question: question).id(question.id)
    } else {
      Group {
        if let check = browser.capture.review {
          Button("Waiting for the site · Cancel", systemImage: check.devices.symbol) {
            browser.capture.dismiss(check)
          }
          .task(id: check.id) {
            do {
              try await Task.sleep(until: check.until, clock: .continuous)
              browser.capture.dismiss(check)
            } catch {}
          }
        } else if let grant = browser.capture.grant {
          CaptureStop(browser: browser, grant: grant).id(grant.id)
        }
      }
      .controlSize(.large).buttonStyle(.borderedProminent).buttonBorderShape(.capsule)
      .font(.subheadline.weight(.semibold))
      .shadow(color: .black.opacity(0.16), radius: 6, y: 3)
      .padding(.horizontal, 12).padding(.top, 6)
      .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
    }
  }
}
