// Same work as wait_bad.js, with the requests at the same time.
async function price(item) {
  const answer = await fetch(`http://127.0.0.1:${process.argv[2]}/${item}`);
  return Number(await answer.text());
}

async function main() {
  const items = Array.from({ length: 100 }, (_, i) => i);
  const prices = await Promise.all(items.map(price));
  console.log(prices.reduce((a, b) => a + b));
}

main();
