# Slow: every new row is its own transaction.
import os
import sqlite3
import sys

if os.path.exists(sys.argv[1]):
    os.remove(sys.argv[1])
db = sqlite3.connect(sys.argv[1])
db.execute("CREATE TABLE prices (item, price)")
for item in range(200):
    db.execute("INSERT INTO prices VALUES (?, ?)", (item, 42))
    db.commit()
print(db.execute("SELECT count(*) FROM prices").fetchone()[0])
