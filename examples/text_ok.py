# Splits text with regular expressions. NumPy can't help here, so the rule for
# number work must stay quiet.
import re

word, space = re.compile(r"\w+").match, re.compile(r"\W+").match
texts = [f"some words, and more words {i}; " * 100000 for i in range(4)]


def tokens(text):
    pos, count = 0, 0
    while pos < len(text):
        m = word(text, pos) or space(text, pos)
        pos = m.end()
        count += 1
    return count


print(sum(tokens(text) for text in texts))
