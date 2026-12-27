import Foundation

#if canImport(Darwin)
  import Darwin
#else
  import Glibc
#endif

/// Private read-only snapshots, never the URLs returned by Files. A page
/// keeps its approved copies alive until WebKit releases the whole page.
final class UploadCopies: Sendable {
  struct Entry: Identifiable, Sendable {
    let url: URL
    let bytes: UInt64
    var id: URL { url }
  }

  private let directory: URL
  let entries: [Entry]
  let size: UInt64
  private static let staging = FileManager.default.temporaryDirectory.appendingPathComponent(
    "Mellow-Uploads", isDirectory: true)
  private static let cleaned: Void = {
    try? FileManager.default.removeItem(at: staging)
  }()

  static func cleanup() { _ = cleaned }

  private init(_ folder: URL, _ copied: [Entry]) {
    directory = folder
    entries = copied
    size = copied.reduce(0) { $0 + $1.bytes }
  }

  func remove() { try? FileManager.default.removeItem(at: directory) }
  deinit { remove() }

  private static func copy(_ url: URL, to output: URL, room: UInt64) throws -> Entry {
    let input = url.withUnsafeFileSystemRepresentation { path in
      guard let path else { return Int32(-1) }
      return open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
    }
    guard input >= 0 else { throw CocoaError(.fileReadNoPermission) }
    let source = FileHandle(fileDescriptor: input, closeOnDealloc: true)
    defer { try? source.close() }
    var info = stat()
    guard fstat(input, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
      info.st_size >= 0, UInt64(info.st_size) <= room
    else { throw CocoaError(.fileReadTooLarge) }

    let destination = output.withUnsafeFileSystemRepresentation { path in
      guard let path else { return Int32(-1) }
      return open(path, O_WRONLY | O_CLOEXEC | O_CREAT | O_EXCL | O_NOFOLLOW, 0o400)
    }
    guard destination >= 0 else { throw CocoaError(.fileWriteUnknown) }
    let sink = FileHandle(fileDescriptor: destination, closeOnDealloc: true)
    defer { try? sink.close() }
    var left = Int(info.st_size)
    while left > 0 {
      try Task.checkCancellation()
      guard let bytes = try source.read(upToCount: min(128 * 1024, left)), !bytes.isEmpty else {
        throw CocoaError(.fileReadCorruptFile)
      }
      try sink.write(contentsOf: bytes)
      left -= bytes.count
    }
    guard try source.read(upToCount: 1)?.isEmpty != false else {
      throw CocoaError(.fileReadCorruptFile)
    }
    return Entry(url: output, bytes: UInt64(info.st_size))
  }

  private static func snapshot(_ url: URL, to output: URL, room: UInt64) throws -> Entry {
    #if os(iOS)
      let granted = url.startAccessingSecurityScopedResource()
      defer { if granted { url.stopAccessingSecurityScopedResource() } }
      var result: Result<Entry, Error>?
      var issue: NSError?
      NSFileCoordinator().coordinate(readingItemAt: url, options: .withoutChanges, error: &issue) {
        location in
        result = Result { try copy(location, to: output, room: room) }
      }
      if let issue { throw issue }
      guard let result else { throw CocoaError(.fileReadUnknown) }
      return try result.get()
    #else
      return try copy(url, to: output, room: room)
    #endif
  }

  static func prepare(_ files: [URL], remaining: UInt64) throws -> UploadCopies {
    let limits = uploadPolicy()
    guard !files.isEmpty, files.count <= Int(limits.maxFiles), remaining <= limits.maxBytes else {
      throw CocoaError(.fileReadTooLarge)
    }
    cleanup()
    let directory = staging.appendingPathComponent(UUID().uuidString, isDirectory: true)
    var attributes: [FileAttributeKey: Any] = [.posixPermissions: 0o700]
    #if os(iOS)
      attributes[.protectionKey] = FileProtectionType.complete
    #endif
    var entries = [Entry]()
    var room = remaining
    do {
      for (index, selected) in files.enumerated() {
        try Task.checkCancellation()
        let name = selected.lastPathComponent
        guard selected.isFileURL, !selected.hasDirectoryPath, validUploadName(name: name) else {
          throw CocoaError(.fileReadInvalidFileName)
        }
        let folder = directory.appendingPathComponent(String(index), isDirectory: true)
        try FileManager.default.createDirectory(
          at: folder, withIntermediateDirectories: true, attributes: attributes)
        let entry = try snapshot(selected, to: folder.appendingPathComponent(name), room: room)
        entries.append(entry)
        room -= entry.bytes
      }
      try Task.checkCancellation()
      return UploadCopies(directory, entries)
    } catch {
      try? FileManager.default.removeItem(at: directory)
      throw error
    }
  }
}
