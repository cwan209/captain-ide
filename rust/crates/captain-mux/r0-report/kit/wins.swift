import CoreGraphics
import Foundation
let opts = CGWindowListOption(arrayLiteral: .optionAll)
let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as! [[String: Any]]
let filt = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : ""
for w in list {
  let owner = w[kCGWindowOwnerName as String] as? String ?? ""
  if !filt.isEmpty && !owner.contains(filt) { continue }
  let layer = w[kCGWindowLayer as String] as? Int ?? 0
  if layer != 0 { continue }
  let id = w[kCGWindowNumber as String] as? Int ?? 0
  let name = w[kCGWindowName as String] as? String ?? ""
  let b = w[kCGWindowBounds as String] as? [String: Any] ?? [:]
  let on = w[kCGWindowIsOnscreen as String] as? Bool ?? false
  print("\(id)\t\(owner)\t\(on)\t\(b["X"] ?? 0),\(b["Y"] ?? 0),\(b["Width"] ?? 0)x\(b["Height"] ?? 0)\t\(name)")
}
