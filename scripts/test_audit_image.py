import unittest
from audit_image import review


class DependencyReview(unittest.TestCase):
    def test_transitive_dependency_and_cycle(self):
        modules = {"system": {"required": ["auth"]},
                   "auth": {"runtime_dependencies": ["dialog", "system"]},
                   "dialog": {"shared_libs": ["libui"]},
                   "libui": {"class": ["SHARED_LIBRARIES"]},
                   "wallpaper": {"class": ["APPS"]}}
        result = review(modules, ["system"], ["libui", "wallpaper"])
        self.assertEqual(result["reachable_candidates"]["libui"],
                         ["system", "auth", "dialog", "libui"])
        self.assertEqual(result["unproven_candidates"], ["wallpaper"])
        self.assertTrue(result["live_validation_required"])

    def test_missing_modules_are_reported(self):
        result = review({"init": {"required": ["missing"]}}, ["init", "art"], ["home"])
        self.assertEqual(result["unresolved"], ["art", "home", "missing"])
        self.assertEqual(result["unproven_candidates"], [])

    def test_bad_edge_is_not_an_empty_dependency_list(self):
        with self.assertRaises(ValueError):
            review({"init": {"dependencies": "wrong"}}, ["init"], ["home"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
