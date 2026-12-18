import AuthenticationServices
import GlimmerKit
import SwiftUI

/// Onboarding screen: connect Tinsel to your server and sign in.
struct LinkScreen: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.webAuthenticationSession) private var signIn
    @State private var problem: String?
    @State private var busy = false

    private var canLink: Bool {
        !busy && GlimmerClient.origin(from: model.address) != nil
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                Spacer(minLength: 24)

                VStack(spacing: 14) {
                    Image(systemName: "sparkles")
                        .font(.system(size: 36, weight: .semibold))
                        .foregroundStyle(.white)
                        .frame(width: 76, height: 76)
                        .background(
                            LinearGradient(
                                colors: [Color.teal, Color.indigo, Color.pink, Color.orange],
                                startPoint: .bottomLeading,
                                endPoint: .topTrailing
                            ),
                            in: RoundedRectangle(cornerRadius: 20, style: .continuous)
                        )
                        .shadow(color: .indigo.opacity(0.35), radius: 14, y: 6)

                    Text("Tinsel")
                        .font(.largeTitle.weight(.bold))

                    Text("Connect to your lighting server to control lights, playlists, and 3D spatial maps.")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .padding(.horizontal, 24)
                }

                Spacer(minLength: 28)

                VStack(alignment: .leading, spacing: 12) {
                    Text("Server Address")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .padding(.leading, 4)

                    TextField("lights.example.com", text: $model.address)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .keyboardType(.URL)
                        .submitLabel(.go)
                        .onSubmit {
                            if canLink { Task { await link() } }
                        }
                        .padding(14)
                        .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay {
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                        }

                    if let problem {
                        Label(problem, systemImage: "exclamationmark.triangle.fill")
                            .font(.footnote)
                            .foregroundStyle(.red)
                            .padding(.top, 2)
                    }

                    Button {
                        Task { await link() }
                    } label: {
                        Group {
                            if busy {
                                HStack(spacing: 8) {
                                    ProgressView().tint(.white)
                                    Text("Connecting…")
                                }
                            } else {
                                Text("Connect")
                                    .fontWeight(.semibold)
                            }
                        }
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 6)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.large)
                    .disabled(!canLink)
                    .padding(.top, 6)
                }
                .padding(.horizontal, 24)

                Spacer(minLength: 40)
            }
            .background(Color(uiColor: .systemGroupedBackground).ignoresSafeArea())
        }
    }

    private func link() async {
        guard let origin = GlimmerClient.origin(from: model.address) else { return }
        busy = true
        problem = nil
        defer { busy = false }
        let request = LinkRequest(origin: origin)
        do {
            _ = try await signIn.authenticate(using: request.page, callbackURLScheme: LinkRequest.callbackScheme)
            model.linked(origin: origin, as: try await request.claim())
        } catch let error as ASWebAuthenticationSessionError where error.code == .canceledLogin {
            // Closed without linking: nothing to say.
        } catch {
            problem = error.localizedDescription
        }
    }
}
