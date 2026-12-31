import SwiftUI
import UIKit

private struct FilesPicker: UIViewControllerRepresentable {
  let source: URL
  let done: () -> Void
  @MainActor
  final class Coordinator: NSObject, UIDocumentPickerDelegate {
    private let done: () -> Void
    init(_ done: @escaping () -> Void) { self.done = done }
    func documentPicker(
      _ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]
    ) { done() }
    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) { done() }
  }
  func makeCoordinator() -> Coordinator { Coordinator(done) }
  func makeUIViewController(context: Context) -> UIDocumentPickerViewController {
    let picker = UIDocumentPickerViewController(forExporting: [source], asCopy: true)
    picker.delegate = context.coordinator
    return picker
  }
  func updateUIViewController(_ controller: UIDocumentPickerViewController, context: Context) {}
}

struct DownloadView: View {
  let browser: Browsing
  let file: FileDownload
  @Environment(\.look) private var look
  @State private var exporting = false
  // Files answers after its copy or a cancel. An inactive scene removes an
  // isolated Space, which closes this sheet while the file is still needed.
  @State private var answered = false

  private func size(_ bytes: Int64) -> String {
    ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
  }
  private var detail: String {
    if file.phase == .ready { return size(file.received) }
    let total = file.expected.map(size)
    if file.phase == .review { return total ?? "Size unknown" }
    let current = size(file.received)
    return total.map { "\(current) of \($0)" } ?? "\(current) received"
  }

  var body: some View {
    let compact = file.phase == .receiving
    ZStack(alignment: compact ? .top : .bottom) {
      if !compact {
        Color.black.opacity(0.33).ignoresSafeArea().onTapGesture { browser.dismissDownload(file) }
      }
      VStack(alignment: .leading, spacing: 14) {
        HStack(spacing: 14) {
          Image(systemName: file.phase == .ready ? "checkmark" : "arrow.down.to.line")
            .foregroundStyle(look.accent).frame(width: 42, height: 42).background(
              look.selected, in: RoundedRectangle(cornerRadius: 13))
          VStack(alignment: .leading, spacing: 4) {
            Text(file.info.name).font(.headline).foregroundStyle(look.ink).lineLimit(
              compact ? 1 : 4
            ).truncationMode(.middle)
            Text(detail).font(.footnote).foregroundStyle(look.sub)
          }
          Spacer(minLength: 0)
          if compact {
            Button {
              browser.dismissDownload(file)
            } label: {
              Image(systemName: "xmark").frame(width: 44, height: 44)
            }.accessibilityLabel("Cancel download")
          }
        }
        if compact {
          if let total = file.expected, total > 0 {
            ProgressView(value: Double(file.received), total: Double(total))
          } else {
            ProgressView()
          }
        } else {
          Text(file.info.origin).font(.subheadline)
            .foregroundStyle(file.info.origin.hasPrefix("https://") ? look.ink : Color.red)
          if browser.separate {
            Text("The file will be saved outside this Space.").font(.footnote).foregroundStyle(
              look.sub)
          }
          Divider()
          HStack {
            Spacer()
            Button("Cancel", role: .cancel) { browser.dismissDownload(file) }
            if file.phase == .ready {
              Button("Save to Files…") { exporting = true }.buttonStyle(.borderedProminent)
            } else {
              Button("Download") { browser.confirmDownload(file) }.buttonStyle(.borderedProminent)
            }
          }
        }
      }
      .padding(18).frame(maxWidth: 420)
      .background(look.card, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
      .shadow(color: .black.opacity(0.17), radius: 19, y: 7)
      .padding(12)
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: compact ? .top : .bottom)
    .sheet(
      isPresented: $exporting, onDismiss: { if answered { browser.dismissDownload(file) } }
    ) {
      if let source = file.url {
        FilesPicker(source: source) {
          answered = true
          exporting = false
        }
      }
    }
  }
}
