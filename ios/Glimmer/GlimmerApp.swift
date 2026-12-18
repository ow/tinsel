import GlimmerKit
import SwiftUI

@main
struct GlimmerApp: App {
    @StateObject private var model = AppModel()
    @State private var tab = 0

    var body: some Scene {
        WindowGroup {
            Group {
                if model.client == nil {
                    LinkScreen()
                } else {
                    TabView(selection: $tab) {
                        LightsScreen()
                            .tabItem { Label("Lights", systemImage: "lightbulb") }
                            .tag(0)
                        MapsScreen()
                            .tabItem { Label("Spaces", systemImage: "cube.transparent") }
                            .tag(1)
                        PlaylistLibraryScreen()
                            .tabItem { Label("Playlists", systemImage: "music.note.list") }
                            .tag(2)
                    }
                    .onAppear { tab = (0...2).contains(model.firstTab) ? model.firstTab : 0 }
                }
            }
            .environmentObject(model)
            .tint(.orange)
        }
    }
}
