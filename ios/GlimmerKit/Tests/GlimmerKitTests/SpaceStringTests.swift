import Foundation
import XCTest
@testable import GlimmerKit

final class SpaceStringTests: XCTestCase {
    func testSpacePickerUsesLightNamesButKeepsControllerIDsAndFallbacks() throws {
        let json = #"""
        {
          "user":"Example","scripts":[],
          "devices":[
            {"id":"front","name":"Twinkly A","ip":"192.0.2.1","kind":"twinkly","enabled":true,"ledCount":100},
            {"id":"side","name":"Twinkly B","ip":"192.0.2.2","kind":"twinkly","enabled":false,"ledCount":0},
            {"id":"split","name":"Twinkly C","ip":"192.0.2.3","kind":"twinkly","enabled":true,"ledCount":200},
            {"id":"bulb","name":"Bulb","ip":"192.0.2.4","kind":"lifx","enabled":true,"ledCount":1}
          ],
          "fixtures":[
            {"fixture":{"id":"light-front","name":"Front fence","deviceId":"front"},"state":{"power":false,"brightness":0.5,"look":{"scriptId":"example"}}},
            {"fixture":{"id":"light-left","name":"Left garland","deviceId":"split"},"state":{"power":false,"brightness":0.5,"look":{"scriptId":"example"}}},
            {"fixture":{"id":"light-right","name":"Right garland","deviceId":"split"},"state":{"power":false,"brightness":0.5,"look":{"scriptId":"example"}}}
          ]
        }
        """#
        let state = try JSONDecoder().decode(AppState.self, from: Data(json.utf8))
        XCTAssertEqual(state.spaceStrings.map(\.id), ["front", "side", "split"])
        XCTAssertEqual(state.spaceStrings.map(\.name), ["Front fence", "Twinkly B", "Left garland, Right garland"])
        XCTAssertFalse(state.spaceStrings[1].controller.enabled)
        XCTAssertEqual(state.spaceStrings[2].controller.ledCount, 200)
    }
}
