import http from "node:http";

const port = Number(process.env.PORT ?? 3000);

const server = http.createServer((req, res) => {
  res.writeHead(200, { "Content-Type": "application/json" });
  res.end(
    JSON.stringify({
      app: "igris-node-ts-app",
      method: req.method,
      path: req.url,
      status: "ok",
    })
  );
});

server.listen(port, () => {
  console.log(`Server listening at http://localhost:${port}`);
});
