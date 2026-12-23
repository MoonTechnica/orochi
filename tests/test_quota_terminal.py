import datetime
import importlib.util
import json
from pathlib import Path
import unittest
s=importlib.util.spec_from_file_location('quota_terminal', Path(__file__).resolve().parents[1]/'src/quota_terminal.py')
m=importlib.util.module_from_spec(s);s.loader.exec_module(m)

class QuotaTerminal(unittest.TestCase):
    def test_resets_match_the_acp_error_parser(self):
        cases = Path(__file__).parent / 'fixtures' / 'quota_resets.json'
        def instant(s):
            return int(datetime.datetime.fromisoformat(s.replace('Z', '+00:00')).timestamp())
        for now, notice, expected in json.loads(cases.read_text()):
            with self.subTest(notice=notice):
                self.assertEqual(m.reset_at(notice, instant(now)), instant(expected) if expected else None)

    def test_partial_ansi_updates_replace_old_percentages(self):
        s=m.Screen()
        s.feed('Current session\r\n40% used\r\nResets 3:40am (Asia/Tokyo)')
        s.feed('\x1b[2;1H4')
        s.feed('2% used\x1b[2;9H\x1b[K')
        w=m.parse_screen('claude_usage',s.text(),1789487000)
        self.assertEqual(len(w),1)
        self.assertAlmostEqual(w[0]['remaining'],.58)
        self.assertGreater(w[0]['reset_at'],1789487000)
    def test_context_usage_and_unlabeled_percentages_are_not_quota(self):
        for kind in ('claude_usage','antigravity_usage'):
            self.assertEqual(m.parse_screen(kind,'Context window remaining: 99%\nTokens: 70% used',0),[])
    def test_model_scoped_antigravity_windows_require_direction_and_id(self):
        w=m.parse_screen('antigravity_usage','Model Quotas\ngemini-3.1-pro 23% remaining\nclaude-sonnet 100% used\nFriendly Model 55%',0)
        self.assertEqual(len(w),2)
        self.assertEqual(w[0]['model'],'gemini-3.1-pro')
        self.assertEqual(w[1]['remaining'],0)
    def test_antigravity_models_and_quota_page_gives_one_pool_per_group(self):
        page = (
            "└ Models & Quota\n"
            "  Account: someone@example.com\n"
            "GEMINI MODELS\n"
            "  Models within this group: Gemini Flash, Gemini Pro\n"
            "  Weekly Limit Remaining\n"
            "    [██████████████████████████████████████████████████] 100.00%\n"
            "    Quota available\n"
            "CLAUDE AND GPT MODELS\n"
            "  Weekly Limit Used\n"
            "    [█████████████████████░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░] 40.00%\n"
        )
        w = m.parse_screen('antigravity_usage', page, 0)
        by_bucket = {x['bucket']: x for x in w}
        self.assertEqual(set(by_bucket), {'antigravity/gemini', 'antigravity/claude-and-gpt'})
        self.assertAlmostEqual(by_bucket['antigravity/gemini']['remaining'], 1.0)
        self.assertAlmostEqual(by_bucket['antigravity/claude-and-gpt']['remaining'], 0.6)
        self.assertTrue(all(x['model'] is None and not x['affects_routing'] for x in w))
    def test_claude_fable_week_is_read_beside_the_week_and_never_routed_on(self):
        page = (
            "Current week (all models)\n"
            "████████████████████████████████████████████████▌  97% used\n"
            "Resets Nov 10 at 9pm (Asia/Tokyo)\n"
            "Current week (Fable)\n"
            "██████████████████████████████████████████████████ 100% used\n"
            "Resets Nov 10 at 9pm (Asia/Tokyo)\n"
        )
        w = {x['bucket']: x for x in m.parse_screen('claude_usage', page, 1789487000)}
        self.assertAlmostEqual(w['seven_day']['remaining'], 0.03)
        self.assertAlmostEqual(w['seven_day_fable']['remaining'], 0.0)
        self.assertTrue(w['seven_day']['affects_routing'])
        self.assertFalse(w['seven_day_fable']['affects_routing'])
        self.assertTrue(all(x['model'] is None for x in w.values()))
    def test_a_note_after_a_label_does_not_hide_the_week(self):
        # As drawn on 2026-12-23, with twice the usual week for the holidays.
        page = (
            "Current week (all models) · 2x\n"
            "█┃                      ▌                          2% used\n"
            "Resets Dec 29 at 9pm (Asia/Tokyo) · day 1 of 7\n"
            "Up to 2x usage until Jan 3, 4pm PT · Terms apply: clau.de/2x-terms\n"
            "Current week (Fable)\n"
            " ┃                                                 0% used\n"
            "Resets Dec 29 at 9pm (Asia/Tokyo)\n"
        )
        w = {x['bucket']: x for x in m.parse_screen('claude_usage', page, 1797955443)}
        self.assertAlmostEqual(w['seven_day']['remaining'], 0.98)
        self.assertTrue(w['seven_day']['affects_routing'])
        self.assertEqual(w['seven_day']['reset_at'], 1798545600)
        self.assertAlmostEqual(w['seven_day_fable']['remaining'], 1.0)
    def test_a_family_that_gets_a_week_of_its_own_later_is_read_too(self):
        page = "Current week (Novella)\n██ 40% used\nResets Dec 29 at 9pm (Asia/Tokyo)\n"
        w = m.parse_screen('claude_usage', page, 1797955443)
        self.assertEqual([(x['bucket'], x['affects_routing']) for x in w], [('seven_day_novella', False)])
    def test_split_escape_and_stale_text_clearing(self):
        s=m.Screen();s.feed('Current session\r\n42% used\x1b[');s.feed('2J\x1b[HContext 90% used')
        self.assertEqual(m.parse_screen('claude_usage',s.text(),0),[])

if __name__ == '__main__': unittest.main()
