import { useState } from "react";

export default function App() {
  const [count, setCount] = useState<number>(0);

  return (
    <main className="card">
      <h1>Igris React + TypeScript</h1>
      <p>Type-safe React starter ready for rapid iteration.</p>
      <button onClick={() => setCount((c) => c + 1)}>Count: {count}</button>
    </main>
  );
}
