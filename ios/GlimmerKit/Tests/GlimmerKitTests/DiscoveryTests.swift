import Foundation
import XCTest

@testable import GlimmerKit

final class DiscoveryTests: XCTestCase {
    private func decode(_ json: String) throws -> [DiscoveredDevice] {
        try JSONDecoder().decode([DiscoveredDevice].self, from: Data(json.utf8))
    }

    func testDeviceReportedNameWinsAndModelStaysReadable() throws {
        let device = try XCTUnwrap(decode("""
            [{"ip":"192.0.2.10","name":"Twinkly_123ABC","reportedName":" Front fence ",
              "product":"Twinkly Plus","productCode":"TWPLUSCTRL23","leds":1000}]
            """).first)
        XCTAssertEqual(device.displayName, "Front fence")
        XCTAssertEqual(device.modelName, "Twinkly Plus")
        XCTAssertEqual(device.leds, 1000)
    }

    func testFactoryIdentifiersAndRawCodesDontBecomeDisplayNames() throws {
        let rows = try decode("""
            [{"ip":"192.0.2.10","name":"Twinkly_123ABC","product":"TWPLUSCTRL23","productCode":"TWPLUSCTRL23"},
             {"ip":"192.0.2.11","name":"Twinkly_000011","product":"UNKNOWN23","productCode":"UNKNOWN23"},
             {"ip":"192.0.2.12","name":"Twinkly_000012","reportedName":"Twinkly_000012","product":"Twinkly Reindeer"}]
            """)
        XCTAssertEqual(rows.map(\.displayName), ["Twinkly Plus", "Twinkly", "Twinkly Reindeer"])
    }

    func testBatchNamesDontClashWithEachOtherOrExistingDeviceSlugs() throws {
        let rows = try decode("""
            [{"ip":"192.0.2.10","name":"Twinkly_1","reportedName":"Front fence"},
             {"ip":"192.0.2.11","name":"Twinkly_2","reportedName":"Front fence"},
             {"ip":"192.0.2.12","name":"Twinkly_3","reportedName":"🎄","product":"Twinkly Plus"}]
            """)
        let names = DiscoveredDevice.suggestedNames(for: rows, avoiding: ["front-fence", "Front / Fence 2"])
        XCTAssertEqual(names["192.0.2.10"], "Front fence 3")
        XCTAssertEqual(names["192.0.2.11"], "Front fence 4")
        XCTAssertEqual(names["192.0.2.12"], "Twinkly Plus")
    }
}
