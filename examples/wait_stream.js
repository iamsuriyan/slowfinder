// One big answer that arrives slowly, read in pieces. Needs wait_server.py.
async function main() {
  const answer = await fetch(`http://127.0.0.1:${process.argv[2]}/big`);
  let size = 0;
  for await (const part of answer.body) size += part.length;
  console.log(size);
}

main();
