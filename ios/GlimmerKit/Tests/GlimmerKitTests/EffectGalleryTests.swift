import XCTest
@testable import GlimmerKit

final class EffectGalleryTests: XCTestCase {
    func testGalleryFrameDecodesUnicodeIDAndPackedRGB() throws {
        let id = Array("auróra".utf8)
        let rgb: [UInt8] = [0, 150, 255, 255, 80, 0]
        let bytes = Data([UInt8(id.count)] + id + rgb)
        let frame = try XCTUnwrap(EffectGalleryFrame(bytes, pixels: 2))
        XCTAssertEqual(frame.scriptID, "auróra")
        XCTAssertEqual(frame.rgb, rgb)
    }

    func testBadFramesAreIgnored() {
        XCTAssertNil(EffectGalleryFrame(Data(), pixels: 2))
        XCTAssertNil(EffectGalleryFrame(Data([9, 0, 0, 0]), pixels: 1))
        XCTAssertNil(EffectGalleryFrame(Data([1, 255, 0, 0, 0]), pixels: 1))
        XCTAssertNil(EffectGalleryFrame(Data([1, 65, 0, 0, 0]), pixels: 2))
    }

    func testGalleryJobsAndVisibilityUseTheExistingProtocol() throws {
        let job = try GlimmerClient.effectGalleryJob(for: "Front Porch")
        let fields = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(job.utf8)) as? [String: String])
        XCTAssertEqual(fields, ["kind": "effect", "fixtureId": "Front Porch"])
        let notice = try GlimmerClient.effectGalleryVisible(["rainbow", "twinkle"])
        let visible = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(notice.utf8)) as? [String: [String]])
        XCTAssertEqual(visible, ["visible": ["rainbow", "twinkle"]])
        XCTAssertTrue(EffectPreviewLayout.curtain.isUsefulForGallery)
        XCTAssertEqual(EffectPreviewLayout.curtain.points.count, 625)
        let flat = try JSONDecoder().decode(EffectPreviewLayout.self,
            from: Data(#"{"aspect":1,"points":[[0,0.5,0],[1,0.5,0]]}"#.utf8))
        XCTAssertTrue(flat.isUsable)
        XCTAssertFalse(flat.isUsefulForGallery)
    }
}
