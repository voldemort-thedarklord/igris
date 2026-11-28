import { useState } from "react";

export default function App() {
  const [count, setCount] = useState(0);
  return (
    <main className="card">
      <h1>Nova React + Vite</h1>
      <button onClick={() => setCount((c) => c + 1)}>Count: {count}</button>
    </main>
  );
}
