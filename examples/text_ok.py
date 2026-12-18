# Splits text with regular expressions. NumPy can't help here, so the rule for
# number work must stay quiet.
import re

word, space = re.compile(r"\w+").match, re.compile(r"\W+").match
text = "some words, and more words; " * 100000


def tokens(text):
    pos, count = 0, 0
    while pos < len(text):
        m = word(text, pos) or space(text, pos)
        pos = m.end()
        count += 1
    return count


print(sum(tokens(text) for _ in range(4)))
