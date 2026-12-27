import Foundation

// A cancelled sheet can still have a background read in flight. Keeping
// the receipt with the result releases that exact draft even if the
// browser goes away before the result gets back to the main actor.
final class LocalTabCopy: Sendable {
  enum Content: Sendable {
    case choices(LocalIndex)
    case review(LocalReview)
  }

  private let session: Session
  let content: Content
  var ticket: String {
    switch content {
    case .choices(let index): index.ticket
    case .review(let review): review.ticket
    }
  }

  init(_ session: Session, _ content: Content) {
    self.session = session
    self.content = content
  }

  deinit { session.cancelLocalTabs(ticket: ticket) }
  func cancel() { session.cancelLocalTabs(ticket: ticket) }

  func confirm() throws -> String {
    try session.confirmLocalTabs(ticket: ticket)
  }
}

extension Browsing {
  func listLocalTabs() {
    guard !separate, !side.locked, preview == nil, session.canCopyLocalTabs() else { return }
    cancelLocalCopy()
    sheet = .copyLocal
    loadLocalCopy { .choices(try $0.reviewLocalTabs()) }
  }

  func reviewLocalGroup(_ index: Int) {
    guard sheet == .copyLocal, !side.locked, let draft = localCopy,
      case .choices(let source) = draft.content, source.groups.indices.contains(index),
      source.groups[index].tabs > 0 || source.groups[index].folders > 0,
      let choice = UInt32(exactly: index)
    else { return }
    loadLocalCopy { core in
      .review(try core.selectLocalTabs(ticket: draft.ticket, index: choice))
    }
  }

  private func loadLocalCopy(
    _ work: @escaping @Sendable (Session) throws -> LocalTabCopy.Content
  ) {
    localCopy = nil
    let token = UUID()
    localRequest = token
    write({ core -> Result<LocalTabCopy, Error> in
      Result { LocalTabCopy(core, try work(core)) }
    }) { [weak self] result in
      guard let self, self.localRequest == token, self.sheet == .copyLocal, !self.side.locked else {
        return
      }
      localRequest = nil
      switch result {
      case .success(let copy): localCopy = copy
      case .failure(let error):
        sheet = nil
        message = (error as? LabError)?.userMessage ?? "Couldn’t read local tabs. Try again."
      }
    }
  }

  func cancelLocalCopy() {
    localRequest = nil
    localCopy?.cancel()
    localCopy = nil
  }

  func confirmLocalCopy() {
    guard sheet == .copyLocal, !side.locked, let draft = localCopy,
      case .review = draft.content
    else { return }
    // Only the explicit save moves the live ticket out of the review sheet.
    localCopy = nil
    sheet = nil
    write({ _ in try draft.confirm() }) { [weak self] space in
      guard let self else { return }
      if !space.isEmpty { choose(space) }
      reveal = !docked
      message = "Copied to sync. Select a tab to load it."
    }
  }
}
