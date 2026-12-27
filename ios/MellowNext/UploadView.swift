import SwiftUI
import UIKit
import UniformTypeIdentifiers

private struct DocumentSelection: UIViewControllerRepresentable {
  let multiple: Bool
  let done: @MainActor ([URL]) -> Void

  @MainActor
  final class Coordinator: NSObject, UIDocumentPickerDelegate {
    private var done: (@MainActor ([URL]) -> Void)?
    init(_ done: @escaping @MainActor ([URL]) -> Void) { self.done = done }

    func documentPicker(
      _ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]
    ) {
      let callback = done
      done = nil
      callback?(urls)
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
      documentPicker(controller, didPickDocumentsAt: [])
    }
  }

  func makeCoordinator() -> Coordinator { Coordinator(done) }
  func makeUIViewController(context: Context) -> UIDocumentPickerViewController {
    let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.data], asCopy: false)
    picker.allowsMultipleSelection = multiple
    picker.delegate = context.coordinator
    return picker
  }
  func updateUIViewController(_ controller: UIDocumentPickerViewController, context: Context) {}
}

struct UploadView: View {
  let browser: Browsing
  let request: SiteUpload
  @Environment(\.look) private var look
  @State private var choosing = false
  @State private var selected = [URL]()
  @State private var ready: SiteUpload.Phase?

  private func size(_ bytes: UInt64) -> String {
    ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file)
  }

  private func cancel() { browser.cancelUpload(request) }

  private func dismissPicker() {
    let files = selected
    selected = []
    guard !files.isEmpty else {
      cancel()
      return
    }
    Task { await browser.prepareUpload(request, files: files) }
  }

  var body: some View {
    ZStack {
      Color.black.opacity(0.35).ignoresSafeArea().onTapGesture { cancel() }.accessibilityHidden(
        true)
      ViewThatFits(in: .vertical) {
        content
        ScrollView { content }
      }
      .background(look.card, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
      .shadow(color: .black.opacity(0.19), radius: 24, y: 7)
      .frame(maxWidth: 430).padding(16)
    }
    .accessibilityAddTraits(.isModal)
    .accessibilityAction(.escape, cancel)
    .task(id: request.phase) {
      ready = nil
      let phase = request.phase
      do {
        try await Task.sleep(for: .milliseconds(250))
        if request.phase == phase { ready = phase }
        try await Task.sleep(for: .seconds(180))
        if request.phase == phase { cancel() }
      } catch {}
    }
    .sheet(isPresented: $choosing, onDismiss: dismissPicker) {
      DocumentSelection(multiple: request.multiple) { files in
        selected = files
        choosing = false
      }
    }
  }

  private var content: some View {
    VStack(alignment: .leading, spacing: 14) {
      VStack(alignment: .leading, spacing: 5) {
        Text("File request").font(.footnote.weight(.medium)).foregroundStyle(look.accent)
        Text(verbatim: request.origin).font(.headline).fixedSize(horizontal: false, vertical: true)
          .accessibilityAddTraits(.isHeader)
      }
      Divider()
      if let files = request.copies {
        let count = files.entries.count
        let label = count == 1 ? "1 file" : "\(count) files"
        Text(verbatim: "\(label) · \(size(files.size))").font(.subheadline)
        VStack(spacing: 9) {
          ForEach(files.entries) { item in
            HStack(alignment: .firstTextBaseline, spacing: 8) {
              Text(verbatim: item.url.lastPathComponent).font(.subheadline).privacySensitive()
                .fixedSize(horizontal: false, vertical: true)
              Spacer(minLength: 4)
              Text(verbatim: size(item.bytes)).font(.caption).foregroundStyle(look.sub)
                .fixedSize(horizontal: true, vertical: true)
            }
          }
        }.padding(12).background(look.sub.opacity(0.08), in: RoundedRectangle(cornerRadius: 12))
        Text("This page or a site embedded in it can read and keep a copy of your selection.").font(
          .callout)
      } else if request.phase == .preparing {
        ProgressView(
          request.count == 1 ? "Preparing a temporary copy…" : "Preparing temporary copies…")
      } else if request.phase == .request {
        Text(
          request.multiple
            ? "Choose up to \(uploadPolicy().maxFiles) files. You can check the names and sizes before sharing."
            : "Choose one file. You can check the name and size before sharing."
        )
        .font(.callout)
      }
      HStack(spacing: 14) {
        Spacer(minLength: 0)
        Button("Cancel", role: .cancel, action: cancel).buttonStyle(.bordered)
          .keyboardShortcut(.cancelAction)
        if request.phase == .request {
          Button(request.multiple ? "Choose files…" : "Choose file…") {
            if ready == .request && request.choose() { choosing = true }
          }.buttonStyle(.borderedProminent).disabled(ready != .request)
        } else if request.phase == .review {
          Button(request.count == 1 ? "Share file" : "Share files") {
            if ready == .review { browser.shareUpload(request) }
          }.buttonStyle(.borderedProminent).disabled(ready != .review)
        }
      }
    }.padding(20)
  }
}
