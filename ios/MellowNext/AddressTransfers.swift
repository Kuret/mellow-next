import Foundation

extension Browsing {
  private func canTransfer(_ request: AddressMove) -> Bool {
    guard !side.locked, request.available, preview == nil, offered == nil else { return false }
    guard let page = pages[request.tab] else { return true }
    return page.canReopen && !page.local && page.url == request.url
  }

  func reviewAddress(_ tab: String, to target: String) {
    switch sheet {
    case .move(let pickup) where pickup.source == tab: break
    case .unfinished: break
    default: return
    }
    let previous = sheet
    write({ try $0.reviewAddressMove(tab: tab, target: target) }) { [weak self] request in
      guard let self, sheet == previous else { return }
      if canTransfer(request) || request.receipt != nil {
        sheet = .confirmMove(request)
      } else {
        sheet = nil
        message = "Open this tab’s saved address before moving it."
      }
    }
  }

  func confirmAddress(_ request: AddressMove) {
    guard sheet == .confirmMove(request) else { return }
    sheet = nil
    guard canTransfer(request) else {
      message = "The page changed. Review the address again."
      return
    }
    write({ core in
      let outcome = Result { try core.confirmAddressMove(request: request) }
      return (outcome, core.pendingAddressMoves())
    }) { [weak self] result in
      guard let self, !side.locked else { return }
      pendingMoves = result.1
      switch result.0 {
      case .success:
        // Leave the renderer in its original Space. refresh() retains edited pages.
        message = "Address moved to \(request.target.label)."
      case .failure(let error):
        if pendingMoves.contains(where: { $0.tab == request.tab }) {
          message = "An address move was interrupted. Open Unfinished moves to review it."
        } else {
          message = (error as? LabError)?.userMessage ?? "Couldn’t save this change. Try again."
        }
      }
    }
  }

  func stopMove(_ request: AddressMove) {
    guard sheet == .confirmMove(request), let receipt = request.receipt else { return }
    sheet = nil
    write({ core in
      try core.stopAddressMove(tab: request.tab, receipt: receipt)
      return core.pendingAddressMoves()
    }) { [weak self] moves in
      self?.pendingMoves = moves
    }
  }
}
