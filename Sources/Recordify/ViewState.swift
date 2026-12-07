import SwiftUI

/// Local view state held via `@StateObject`.
///
/// In the macOS 27 SDK `@State` is a macro whose plugin ships only with Xcode, so views that use it
/// don't compile with the Command Line Tools alone. This keeps the project buildable with `swift build`.
final class ViewState<Value>: ObservableObject {
    @Published var value: Value

    init(_ value: Value) {
        self.value = value
    }
}
