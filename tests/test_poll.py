import unittest
from unittest.mock import patch
from contextlib import redirect_stdout
from io import StringIO
from lap_auto.__main__ import main, poll


class API:
    def __init__(self):
        self.requests = []

    def get_updates(self, offset=None, timeout=25):
        self.requests.append((offset, timeout))
        if len(self.requests) == 1:
            return [{"update_id": 100, "message": {"text": "/restart"}}]
        if len(self.requests) == 2:
            return [{"update_id": 104}, {"update_id": 102}, {"update_id": 102}, {"update_id": 100}]
        return [{"update_id": 104}, {"update_id": 105}]


class Controller:
    def __init__(self):
        self.actions = []

    def handle(self, update):
        self.actions.append(update["update_id"])
        if update["update_id"] == 102:
            raise RuntimeError("delivery failed")


class PollTests(unittest.TestCase):
    def test_no_stale_or_duplicate_updates_even_on_failure(self):
        api, controller = API(), Controller()
        poll(api, controller, max_polls=2, sleep=lambda _: None)
        self.assertEqual(api.requests, [(-1, 0), (101, 25), (105, 25)])
        self.assertEqual(controller.actions, [102, 104, 105])

    def test_identity_mode_never_creates_adb_or_controller(self):
        with (patch("lap_auto.__main__.load_bot_token", return_value="123:testtokenabcdefgh"),
              patch("lap_auto.__main__.TelegramAPI") as api,
              patch("lap_auto.__main__.identify", return_value=123) as identify,
              patch("lap_auto.__main__.AdbClient") as adb,
              patch("lap_auto.__main__.Controller") as controller,
              redirect_stdout(StringIO()) as output):
            self.assertEqual(main(["--identify"]),0)
        identify.assert_called_once()
        adb.assert_not_called()
        controller.assert_not_called()
        self.assertIn("123", output.getvalue())
        self.assertNotIn("testtoken", output.getvalue())


if __name__ == "__main__":
    unittest.main()
