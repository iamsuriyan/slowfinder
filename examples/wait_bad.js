// Slow: asks for 100 prices, one after another. Needs wait_server.py.
async function price(item) {
  const answer = await fetch(`http://127.0.0.1:${process.argv[2]}/${item}`);
  return Number(await answer.text());
}

async function main() {
  let total = 0;
  for (let item = 0; item < 100; item++) {
    total += await price(item);
  }
  console.log(total);
}

main();
