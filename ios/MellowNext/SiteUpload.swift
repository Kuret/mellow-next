import Foundation
import Observation

@MainActor @Observable
final class SiteUpload: Identifiable {
  enum Phase { case request, choosing, preparing, review, closed }

  let id = UUID()
  let owner: UUID
  let address: String
  let origin: String
  let multiple: Bool
  private(set) var phase: Phase = .request
  private(set) var copies: UploadCopies?
  private(set) var count = 0
  @ObservationIgnored private var work: Task<UploadCopies, Error>?
  @ObservationIgnored private var handler: (@MainActor ([URL]?) -> Void)?

  fileprivate init(
    page: BrowserPage, origin: String, multiple: Bool,
    completion: @escaping @MainActor ([URL]?) -> Void
  ) {
    owner = page.key
    address = page.url
    self.origin = origin
    self.multiple = multiple
    self.handler = completion
  }

  func choose() -> Bool {
    guard phase == .request else { return false }
    phase = .choosing
    return true
  }

  fileprivate func prepare(_ files: [URL], kept: [UploadCopies]) async throws {
    guard phase == .choosing, !files.isEmpty, multiple || files.count == 1,
      kept.reduce(files.count, { $0 + $1.entries.count }) <= 64
    else { throw CocoaError(.fileReadUnsupportedScheme) }
    count = files.count
    phase = .preparing
    let remaining = uploadPolicy().maxBytes - kept.reduce(UInt64(0)) { $0 + $1.size }
    let job = Task.detached(priority: .userInitiated) {
      try UploadCopies.prepare(files, remaining: remaining)
    }
    work = job
    let result = try await withTaskCancellationHandler(
      operation: {
        try await job.value
      }, onCancel: { job.cancel() })
    guard phase == .preparing, !Task.isCancelled else { throw CancellationError() }
    work = nil
    copies = result
    phase = .review
  }

  fileprivate func finish(_ urls: [URL]?) {
    let action = handler
    handler = nil
    phase = .closed
    work?.cancel()
    work = nil
    if urls == nil { copies?.remove() }
    copies = nil
    action?(urls)
  }
}

extension Browsing {
  func requestFiles(
    from page: BrowserPage, source: String, multiple: Bool,
    completion: @escaping @MainActor ([URL]?) -> Void
  ) {
    guard capture.prompt == nil, upload == nil, question == nil, canAsk(page),
      let origin = siteOrigin(page: page.url), siteOrigin(page: source) == origin
    else {
      completion(nil)
      return
    }
    upload = SiteUpload(page: page, origin: origin, multiple: multiple, completion: completion)
  }

  private func fileOwner(_ request: SiteUpload) -> BrowserPage? {
    guard upload === request, let page = active, page.key == request.owner,
      page.url == request.address,
      question == nil, canAsk(page)
    else { return nil }
    return page
  }

  func prepareUpload(_ request: SiteUpload, files: [URL]) async {
    guard upload === request, request.phase == .choosing else { return }
    guard let page = fileOwner(request), !files.isEmpty else {
      cancelUpload(request)
      return
    }
    do {
      try await request.prepare(files, kept: page.files)
      if fileOwner(request) == nil { cancelUpload(request) }
    } catch {
      guard upload === request else { return }
      cancelUpload(request)
      if !(error is CancellationError) {
        message =
          "Couldn’t read the selection. Choose files with usable names, up to 256 MiB in total."
      }
    }
  }

  func shareUpload(_ request: SiteUpload) {
    guard request.phase == .review, let files = request.copies, let page = fileOwner(request) else {
      return
    }
    upload = nil
    page.files.append(files)
    page.input()
    request.finish(files.entries.map(\.url))
  }

  func cancelUpload(_ request: SiteUpload) {
    guard upload === request else { return }
    upload = nil
    request.finish(nil)
  }

  func cancelRequests(from page: BrowserPage? = nil) {
    capture.cancel(from: page)
    if page == nil || offeredLink?.owner == page?.key { offeredLink = nil }
    cancelQuestion(from: page)
    if let request = upload, page == nil || request.owner == page?.key {
      cancelUpload(request)
    }
  }
}
