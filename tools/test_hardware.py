"""Check the RF wiring and named events against the desktop input list."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
PINS = [
    ['PB12', 'PB13', 'PB14', 'PB15'],
    ['PA1', 'PA2', 'PA3', 'PA4'],
    ['PB0', 'PB1', 'PB10', 'PB11'],
    ['PA15', 'PB3', 'PB4', 'PB5'],
]


class Wiring(unittest.TestCase):
    def test_rf_inputs(self):
        main = (ROOT / 'firmware/stm32f103/src/main.rs').read_text()
        actions = (ROOT / 'desktop/src/actions.rs').read_text()
        doc = (ROOT / 'hardware/STM32F103.md').read_text()
        inputs = actions.split('pub const INPUTS:', 1)[1].split('= [', 1)[1].split('];', 1)[0]
        expected = [(pin, f'RF{group} D{index}') for group, pins in enumerate(PINS, 1)
                    for index, pin in enumerate(pins)]
        matches = re.findall(
            r'Input::new\(p\.(P[A-C]\d+),\s*Pull::Down\),\s*'
            r'b"(RF\d D\d) PRESS\\n",\s*b"(RF\d D\d) RELEASE\\n"', main)
        self.assertEqual(matches, [(pin, key, key) for pin, key in expected])
        self.assertEqual(re.findall(r'"([^"]+)"', inputs), [key for _, key in expected])
        for group, pins in enumerate(PINS, 1):
            self.assertIn(f'RF{group} D0–D3 | {", ".join(pins)} |', doc)


if __name__ == '__main__':
    unittest.main()
