// Slow: plain callbacks, one request after another.
const http = require('node:http');

function next(item, total) {
  if (item === 100) return console.log(total);
  http.get(`http://127.0.0.1:${process.argv[2]}/${item}`, (answer) => {
    let text = '';
    answer.on('data', (part) => (text += part));
    answer.on('end', () => next(item + 1, total + Number(text)));
  });
}

next(0, 0);
