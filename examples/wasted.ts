// Slow in TypeScript: Node does not optimize this for...of loop away.
interface Order {
  id: number;
  customer: number;
  quantity: number;
  discount: number;
  weight: number;
  price: number;
}

function totalPrice(orders: Order[]): number {
  let sum = 0;
  for (const order of orders) {
    sum += order.price;
  }
  return sum;
}

const orders: Order[] = [];
for (let i = 0; i < 2_000_000; i++) {
  orders.push({ id: i, customer: i % 1000, quantity: i % 9, discount: i + 0.5, weight: i + 0.5, price: i % 10 });
}
let total = 0;
for (let k = 0; k < 150; k++) total += totalPrice(orders);
console.log(total);
