import GlimmerKit
import NetworkExtension
import SwiftUI

/// Putting a new string on the home Wi-Fi and adding it to Glimmer.
///
/// The phone notes which strings the server already sees, joins the new
/// string's own setup network, tells it the home network's name and
/// password, and then watches the server for a string it didn't see before.
struct AddStringScreen: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @AppStorage("homeNetwork") private var network = ""
    @State private var password = ""
    @State private var name = ""
    @State private var stage: Stage = .idle
    @State private var problem: String?
    @State private var showDiscovery = false

    enum Stage: Equatable {
        case idle
        case working(String)
        case done(String)
    }

    private var isWorking: Bool {
        if case .working = stage { return true }
        return false
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Button {
                        showDiscovery = true
                    } label: {
                        Label("Find lights on the network", systemImage: "wifi")
                    }
                } footer: {
                    Text("For lights already connected to Wi-Fi. Add several at once.")
                }
                Section {
                    Text("Plug the string in and put it in setup mode: hold the button on its controller until its light changes colour or starts blinking (around ten seconds). It then opens a Wi-Fi network called Twinkly_ and some letters.")
                        .font(.callout)
                } header: {
                    Text("Set up a new string")
                }
                Section {
                    TextField("Network name", text: $network)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    SecureField("Password", text: $password)
                } header: {
                    Text("Your Wi-Fi")
                } footer: {
                    Text("The network the string should join: the one your server is on. Strings only use 2.4 GHz. The password goes to the string and nowhere else.")
                }
                Section("Its name in Tinsel") {
                    TextField("Driveway", text: $name)
                }
                if let problem {
                    Section { Text(problem).foregroundStyle(.red) }
                }
                Section {
                    switch stage {
                    case .idle:
                        Button("Set up the string") { Task { await run() } }
                            .disabled(network.isEmpty || name.trimmingCharacters(in: .whitespaces).isEmpty)
                    case .working(let what):
                        HStack {
                            ProgressView()
                            Text(what).padding(.leading, 8)
                        }
                    case .done(let what):
                        Label(what, systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                        Button("Add another") {
                            name = ""
                            stage = .idle
                        }
                    }
                }
            }
            .navigationTitle("Add Lights")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }.disabled(isWorking)
                }
            }
            .disabled(isWorking)
            .sheet(isPresented: $showDiscovery) { DiscoverStringsScreen() }
        }
        .interactiveDismissDisabled(isWorking)
    }

    private func run() async {
        guard let client = model.client else { return }
        problem = nil
        do {
            // While still on the home network: what is already there.
            stage = .working("Looking at what's already on the network…")
            var known = Set(try await client.state().devices.map(\.ip))
            known.formUnion((try? await client.discover().map(\.ip)) ?? [])

            stage = .working("Joining the string's own network…")
            try await joinSetupNetwork()
            let string = try await identify()

            stage = .working("Telling the \(string.leds)-LED string about \(network)…")
            try await TwinklySetup.join(string, network: network, password: password, session: Self.local)

            // The string drops its network and the phone goes back to its own.
            stage = .working("Waiting for the string to join \(network)…")
            let found = try await appear(client, besides: known)
            let added = try await client.addString(name: name.trimmingCharacters(in: .whitespaces), ip: found.ip)
            password = ""
            stage = .done("\(added.name) is in Tinsel.")
        } catch {
            problem = model.explain(error)
            stage = .idle
        }
    }

    /// Requests to the string must go over Wi-Fi even though its network
    /// has no internet.
    private static let local: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.allowsCellularAccess = false
        config.waitsForConnectivity = false
        return URLSession(configuration: config)
    }()

    private func joinSetupNetwork() async throws {
        let setup = NEHotspotConfiguration(
            ssidPrefix: TwinklySetup.networkPrefix, passphrase: TwinklySetup.networkPassword, isWEP: false)
        // Only for this: the phone goes back to its usual network afterwards.
        setup.joinOnce = true
        do {
            try await NEHotspotConfigurationManager.shared.apply(setup)
        } catch let error as NSError where error.domain == NEHotspotConfigurationErrorDomain {
            switch NEHotspotConfigurationError(rawValue: error.code) {
            case .alreadyAssociated:
                return
            case .userDenied:
                throw TwinklySetup.Failure(errorDescription: "Joining the string's network was declined.")
            default:
                throw TwinklySetup.Failure(
                    errorDescription: "No string in setup mode was found nearby. Check that its light is blinking, and stand close to it.")
            }
        }
    }

    /// The phone takes a moment to be on the string's network for real.
    private func identify() async throws -> TwinklySetup.Found {
        var last: Error?
        for _ in 0..<10 {
            do {
                return try await TwinklySetup.identify(session: Self.local)
            } catch {
                last = error
                try await Task.sleep(for: .seconds(1.5))
            }
        }
        throw last ?? TwinklySetup.Failure(errorDescription: "The string didn't answer.")
    }

    /// Waits for the server to see a string it didn't see before.
    private func appear(_ client: GlimmerClient, besides known: Set<String>) async throws -> DiscoveredDevice {
        for _ in 0..<30 {
            try await Task.sleep(for: .seconds(4))
            // The phone may still be between networks: failures here pass.
            if let found = try? await client.discover().first(where: { !known.contains($0.ip) }) {
                return found
            }
        }
        throw TwinklySetup.Failure(
            errorDescription: "The string took the Wi-Fi details but hasn't shown up. Check the network name and password, and that it is a 2.4 GHz network; then put the string in setup mode and try again.")
    }
}
