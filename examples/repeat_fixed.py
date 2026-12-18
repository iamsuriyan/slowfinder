# Fast: each page is read once, and the text is reused.
import hashlib


def read_page(path, number):
    """Stands in for slow work, such as taking the text out of a PDF page."""
    data = path.encode()
    for _ in range(40_000):
        data = hashlib.sha256(data + bytes([number])).digest()
    return data.hex()


path, pages = "invoice.pdf", range(30)
texts = [read_page(path, n) for n in pages]
# Later, to find the totals, each page is read again.
totals = [text[:4] for text in texts]
print(len(texts), totals[0])
