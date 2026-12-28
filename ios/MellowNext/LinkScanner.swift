import AVFoundation
import SwiftUI
import Vision
import VisionKit

@MainActor
struct LinkScanner: UIViewControllerRepresentable {
  let serverChange: Bool
  let complete: (String?) -> Void

  static func permission() async -> Bool {
    guard DataScannerViewController.isSupported else { return false }
    if AVCaptureDevice.authorizationStatus(for: .video) == .notDetermined {
      guard await AVCaptureDevice.requestAccess(for: .video) else { return false }
    }
    return AVCaptureDevice.authorizationStatus(for: .video) == .authorized
  }

  @MainActor
  final class Coordinator: NSObject, DataScannerViewControllerDelegate {
    private var completion: ((String?) -> Void)?

    private let serverChange: Bool

    init(_ completion: @escaping (String?) -> Void, serverChange: Bool) {
      self.serverChange = serverChange
      self.completion = completion
    }

    func close(_ scanner: DataScannerViewController) {
      completion = nil
      scanner.delegate = nil
      scanner.stopScanning()
    }

    private func finish(_ scanner: DataScannerViewController, _ data: String?) {
      let callback = completion
      close(scanner)
      callback?(data)
    }

    func start(_ scanner: DataScannerViewController) {
      guard completion != nil else { return }
      guard DataScannerViewController.isAvailable else {
        finish(scanner, nil)
        return
      }
      do { try scanner.startScanning() } catch { finish(scanner, nil) }
    }

    func dataScanner(
      _ scanner: DataScannerViewController,
      becameUnavailableWithError error: DataScannerViewController.ScanningUnavailable
    ) {
      finish(scanner, nil)
    }

    func dataScanner(
      _ scanner: DataScannerViewController,
      didAdd addedItems: [RecognizedItem], allItems: [RecognizedItem]
    ) {
      for item in addedItems {
        if case .barcode(let code) = item, let payload = code.payloadStringValue,
          DeviceSetup.recognizes(payload, serverChange: serverChange)
        {
          finish(scanner, payload)
          break
        }
      }
    }
  }

  func makeCoordinator() -> Coordinator { Coordinator(complete, serverChange: serverChange) }

  func makeUIViewController(context: Context) -> DataScannerViewController {
    let scanner = DataScannerViewController(
      recognizedDataTypes: [.barcode(symbologies: [.qr])],
      qualityLevel: .balanced,
      recognizesMultipleItems: false,
      isHighFrameRateTrackingEnabled: false,
      isHighlightingEnabled: true)
    let delegate = context.coordinator
    scanner.delegate = delegate
    Task { @MainActor in delegate.start(scanner) }
    return scanner
  }

  func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {}

  static func dismantleUIViewController(
    _ scanner: DataScannerViewController, coordinator: Coordinator
  ) {
    coordinator.close(scanner)
  }
}
