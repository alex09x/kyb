# KYB (Know Your Business) — session journal prototype: redaction tests with planted secrets
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from kyb_journal.redact import MASK, redact, redact_obj  # noqa: E402

# synthetic values shaped like real credentials; none of them is a real secret
PLANTED = {
    "github": "ghp_" + "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8",
    "github_pat": "github_pat_" + "11ABCDEFG0" + "x" * 60,
    "anthropic": "sk-ant-" + "api03-" + "Zz9" * 12,
    "openai": "sk-proj-" + "Q" * 40,
    "aws": "AKIA" + "ABCDEFGHIJKLMNOP",
    "slack": "xoxb-" + "123456789012-abcdefABCDEF",
    "jwt": "eyJhbGciOiJIUzI1NiJ9." + "eyJzdWIiOiJ0ZXN0In0." + "c2lnbmF0dXJlLXZhbHVl",
    "bearer": "Bearer " + "abcDEF123456ghiJKL789",
    "password": "password=" + "hunter2-correct-horse",
    "api_key": "OPENROUTER_API_KEY: " + "or-v1-0123456789abcdef",
    "url": "postgres://app:" + "S3cretPassw0rd" + "@db.example.internal/orders",
    "pem": "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----",
}
SECRET_PARTS = {
    "github": PLANTED["github"], "github_pat": PLANTED["github_pat"], "anthropic": PLANTED["anthropic"],
    "openai": PLANTED["openai"], "aws": PLANTED["aws"], "slack": PLANTED["slack"], "jwt": PLANTED["jwt"],
    "bearer": "abcDEF123456ghiJKL789", "password": "hunter2-correct-horse", "api_key": "or-v1-0123456789abcdef",
    "url": "S3cretPassw0rd", "pem": "b3BlbnNzaC1rZXktdjEAAAAA",
}


class RedactTest(unittest.TestCase):
    def test_every_planted_secret_is_masked(self):
        for name, text in PLANTED.items():
            with self.subTest(name):
                out, n = redact(f"before {text} after")
                self.assertNotIn(SECRET_PARTS[name], out)
                self.assertIn(MASK, out)
                self.assertGreaterEqual(n, 1)

    def test_ordinary_text_is_left_alone(self):
        for text in ("batch_size: 64", "see src/api.rs:42", "commit e376af0382c0", "token budget is 24 keys",
                     "the password field is required", "Bearer of bad news"):
            with self.subTest(text):
                self.assertEqual(redact(text), (text, 0))

    def test_a_quoted_value_with_spaces_is_masked_whole(self):
        for text in ('password="correct horse battery"', "client_secret: 'a b, c; d'"):
            with self.subTest(text):
                out, n = redact(text)
                self.assertEqual(n, 1)
                for word in ("horse", "battery", "b, c"):
                    self.assertNotIn(word, out)

    def test_an_unterminated_quote_is_masked_to_the_end_of_the_line(self):
        for text in ('password="hunter2-unclosed', 'password="abc private-suffix', "token='x y z\nnext line"):
            with self.subTest(text):
                out, n = redact(text)
                for word in ("hunter2", "private-suffix", "abc", "x y z"):
                    self.assertNotIn(word, out)
                self.assertEqual(n, 1)
        self.assertIn("next line", redact("token='x y z\nnext line")[0])

    def test_json_keys_and_short_values_are_masked(self):
        for text in ('{"password": "hunter2"}', "{'api_key': 'abc'}", "password=abc12", '"client_secret":42'):
            with self.subTest(text):
                out, n = redact(text)
                for word in ("hunter2", "abc", "42"):
                    self.assertNotIn(word, out)
                self.assertEqual(n, 1)

    def test_edge_values_are_masked_and_the_key_is_kept(self):
        self.assertEqual(redact('token="token')[0], 'token="' + MASK)
        self.assertNotIn("hunter2", redact('password="hunter2\\')[0])
        self.assertNotIn("a\\\\", redact('password="a\\\\"')[0])
        self.assertEqual(redact('password="a"')[0], 'password="' + MASK + '"')

    def test_a_quoted_secret_with_the_other_quote_or_an_escape_inside_is_masked_whole(self):
        for text in ('password="ghp_' + "C" * 36 + " don't expose\"", "secret='it\\'s private'", 'api_key="a\\"b c"'):
            with self.subTest(text):
                out, _ = redact(text)
                for word in ("expose", "private", "b c", "don"):
                    self.assertNotIn(word, out)

    def test_a_token_at_the_start_of_a_quoted_secret_leaves_nothing_behind(self):
        out, _ = redact('password="' + PLANTED["github"] + ' extra-private-suffix"')
        self.assertNotIn("extra-private-suffix", out)
        self.assertNotIn(PLANTED["github"], out)

    def test_a_secret_matched_by_two_patterns_is_masked_once(self):
        out, n = redact("token=" + PLANTED["github"])
        self.assertEqual((out, n), ("token=" + MASK, 1))

    def test_nested_values_are_redacted(self):
        obj = {"input": {"command": f"curl -H 'Authorization: {PLANTED['bearer']}' x"}, "list": [PLANTED["aws"]]}
        out, n = redact_obj(obj)
        self.assertEqual(n, 2)
        self.assertNotIn(SECRET_PARTS["bearer"], str(out))
        self.assertNotIn(PLANTED["aws"], str(out))


if __name__ == "__main__":
    unittest.main()
