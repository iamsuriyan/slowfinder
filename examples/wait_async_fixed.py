# Same work as wait_async_bad.py, with the requests at the same time.
import asyncio
import sys


async def price(item):
    reader, writer = await asyncio.open_connection("127.0.0.1", int(sys.argv[1]))
    writer.write(f"GET /{item} HTTP/1.0\r\n\r\n".encode())
    answer = await reader.read()
    writer.close()
    return int(answer.split(b"\r\n\r\n")[1])


async def main():
    print(sum(await asyncio.gather(*[price(item) for item in range(100)])))


asyncio.run(main())
