// Slow, and never ends, like a server: for each order it asks for 5 prices,
// one after another. Needs wait_server.py. Check it with: wait --for 3
async function price(item) {
  const answer = await fetch(`http://127.0.0.1:${process.argv[2]}/${item}`);
  return Number(await answer.text());
}

async function main() {
  for (;;) {
    let total = 0;
    for (let item = 0; item < 5; item++) {
      total += await price(item);
    }
  }
}

main();
