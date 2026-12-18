# Slow: uses uvloop, but still waits for each answer before the next request.
import asyncio
import uvloop
import sys


async def price(item):
    reader, writer = await asyncio.open_connection("127.0.0.1", int(sys.argv[1]))
    writer.write(f"GET /{item} HTTP/1.0\r\n\r\n".encode())
    answer = await reader.read()
    writer.close()
    return int(answer.split(b"\r\n\r\n")[1])


async def main():
    total = 0
    for item in range(100):
        total += await price(item)
    print(total)


uvloop.run(main())
