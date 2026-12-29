import unittest
from lap_auto.__main__ import poll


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


if __name__ == "__main__":
    unittest.main()
