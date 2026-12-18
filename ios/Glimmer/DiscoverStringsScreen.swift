import GlimmerKit
import SwiftUI

/// Finds lights already on the server's network, without reconfiguring their Wi-Fi.
struct DiscoverStringsScreen: View {
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var model: AppModel

    @State private var found: [DiscoveredDevice] = []
    @State private var registered: [String: Device] = [:]
    @State private var selection: Set<String> = []
    @State private var scanning = false
    @State private var scanned = false
    @State private var adding = false
    @State private var errors: [String: String] = [:]
    @State private var problem: String?
    @State private var addedCount = 0

    private var available: [DiscoveredDevice] { found.filter { registered[$0.ip] == nil } }
    private var existing: [DiscoveredDevice] { found.filter { registered[$0.ip] != nil } }

    var body: some View {
        NavigationStack {
            List {
                if scanning {
                    Section { ProgressView("Looking for lights…") }
                } else if scanned && found.isEmpty && problem == nil {
                    ContentUnavailableView(
                        "No lights found", systemImage: "lightbulb.slash",
                        description: Text("Check that your Twinkly lights are powered on and on the same network as your server.")
                    )
                }
                if let problem {
                    Section { Label(problem, systemImage: "exclamationmark.circle").foregroundStyle(.orange) }
                }
                if !available.isEmpty {
                    Section {
                        ForEach(available) { device in
                            let selected = selection.contains(device.ip)
                            Button {
                                if selected { selection.remove(device.ip) }
                                else { selection.insert(device.ip) }
                            } label: {
                                HStack(spacing: 12) {
                                    Image(systemName: selected ? "checkmark.square.fill" : "square")
                                        .foregroundStyle(selected ? Color.accentColor : Color.secondary)
                                        .accessibilityHidden(true)
                                    details(device)
                                }
                            }
                            .buttonStyle(.plain)
                            .accessibilityAddTraits(selected ? .isSelected : [])
                        }
                    } header: {
                        HStack {
                            Text("Found on your network")
                            Spacer()
                            Button(selection.count == available.count ? "Deselect all" : "Select all") {
                                selection = selection.count == available.count ? [] : Set(available.map(\.ip))
                            }
                        }
                        .textCase(nil)
                    }
                }
                if !existing.isEmpty {
                    Section("Already in Tinsel") {
                        ForEach(existing) { device in
                            HStack(spacing: 12) {
                                Image(systemName: "checkmark.circle").foregroundStyle(.secondary)
                                    .accessibilityHidden(true)
                                details(device, savedName: registered[device.ip]?.name)
                            }
                        }
                    }
                }
                if addedCount > 0 {
                    Section {
                        Label("\(addedCount) added", systemImage: "checkmark.circle.fill")
                            .foregroundStyle(.green)
                    }
                }
            }
            .disabled(scanning || adding)
            .navigationTitle("Find lights")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }.disabled(adding)
                }
                ToolbarItem(placement: .confirmationAction) {
                    if adding {
                        ProgressView().accessibilityLabel("Adding lights")
                    } else if !selection.isEmpty {
                        Button("Add (\(selection.count))") { Task { await addSelected() } }
                            .disabled(scanning)
                    } else {
                        Button("Scan again", systemImage: "arrow.clockwise") { Task { await scan() } }
                            .labelStyle(.iconOnly)
                            .disabled(scanning)
                    }
                }
            }
            .task { if !scanned { await scan() } }
        }
        .interactiveDismissDisabled(adding)
    }

    private func details(_ device: DiscoveredDevice, savedName: String? = nil) -> some View {
        let name = savedName ?? device.displayName
        let matching = found.filter { $0.displayName == device.displayName }
        var specs = name == device.modelName ? [] : [device.modelName]
        if let leds = device.leds, leds > 0 { specs.append("\(leds) LEDs") }
        if matching.count > 1, let ending = device.ip.split(separator: ".").last {
            specs.append("Address ends in .\(ending)")
        }
        return VStack(alignment: .leading, spacing: 4) {
            Text(name)
            if !specs.isEmpty {
                Text(specs.joined(separator: " · ")).font(.subheadline).foregroundStyle(.secondary)
            }
            if let error = errors[device.ip] {
                Text(error).font(.footnote).foregroundStyle(.orange)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
    }

    private func scan() async {
        guard let client = model.client, !scanning, !adding else { return }
        scanning = true
        problem = nil
        defer { scanning = false }
        do {
            let response = try await client.discover()
            let state = try await client.state()
            syncRegistered(state)
            var seen: Set<String> = []
            found = response.filter { seen.insert($0.ip).inserted }.sorted {
                let order = $0.displayName.localizedStandardCompare($1.displayName)
                return order == .orderedSame ? $0.ip.localizedStandardCompare($1.ip) == .orderedAscending : order == .orderedAscending
            }
            selection.formIntersection(Set(available.map(\.ip)))
            scanned = true
        } catch {
            if !Task.isCancelled { problem = model.explain(error) }
        }
    }

    private func syncRegistered(_ state: AppState) {
        registered = Dictionary(state.devices.map { ($0.ip, $0) }, uniquingKeysWith: { first, _ in first })
    }

    private func addSelected() async {
        guard let client = model.client, !selection.isEmpty, !scanning, !adding else { return }
        adding = true
        problem = nil
        defer { adding = false }
        do {
            // Recheck the server in case another client added a light since the scan.
            let state = try await client.state()
            syncRegistered(state)
            selection.formIntersection(Set(available.map(\.ip)))
            let batch = available.filter { selection.contains($0.ip) }
            let reserved = state.devices.flatMap { [$0.id, $0.name] } + state.fixtures.map { $0.fixture.name }
            let names = DiscoveredDevice.suggestedNames(for: batch, avoiding: reserved)
            for candidate in batch {
                guard let name = names[candidate.ip] else { continue }
                errors[candidate.ip] = nil
                do {
                    let device = try await client.addString(name: name, ip: candidate.ip)
                    registered[candidate.ip] = device
                    selection.remove(candidate.ip)
                    addedCount += 1
                } catch let error as GlimmerError where error.signedOut {
                    throw error
                } catch {
                    // The API can save a device and then fail to read it. Don't retry a saved row.
                    let addError = error
                    syncRegistered(try await client.state())
                    if registered[candidate.ip] != nil {
                        selection.remove(candidate.ip)
                        addedCount += 1
                        errors[candidate.ip] = "Added, but the light didn’t respond."
                    } else {
                        errors[candidate.ip] = model.explain(addError)
                    }
                }
            }
        } catch {
            problem = model.explain(error)
        }
    }
}
