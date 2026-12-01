from fastapi import FastAPI

app = FastAPI(title="Igris FastAPI App")


@app.get("/")
def read_root():
    return {"message": "Hello from Igris FastAPI!", "status": "ok"}


@app.get("/health")
def health():
    return {"healthy": True}
