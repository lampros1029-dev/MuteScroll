import { vi } from "vitest";

export interface PaddleCall {
  readonly method: string;
  readonly path: string;
  // Request bodies are inspected loosely, so the parsed JSON stays untyped here.
  readonly body: any;
}

export interface FakeTransaction {
  status: string;
  priceIds: string[];
  discountId: string | null;
}

const API = "https://sandbox-api.paddle.com";

/**
 * Answers for sandbox-api.paddle.com in place of the network: creates, reads and patches transactions.
 * Every other address goes to the real `fetch`, so tests can still call their own server. Install it
 * before the server starts, because the billing client keeps the `fetch` it was built with.
 */
export class FakePaddle {
  readonly calls: PaddleCall[] = [];
  readonly transactions = new Map<string, FakeTransaction>();
  /** When set, a request that carries a discount gets this Paddle error. */
  discountError: { readonly status: number; readonly code: string } | undefined;
  /** When set, every request gets this status and an unreadable body. */
  outage: number | undefined;

  install(): this {
    const real = globalThis.fetch;
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
      const url = input instanceof Request ? input.url : String(input);
      return url.startsWith(API) ? Promise.resolve(this.answer(url.slice(API.length), init)) : real(input, init);
    });
    return this;
  }

  /** The calls that would change something at Paddle. */
  writes(): PaddleCall[] {
    return this.calls.filter((call) => call.method !== "GET");
  }

  private answer(path: string, init: RequestInit | undefined): Response {
    const method = init?.method ?? "GET";
    const body: any = typeof init?.body === "string" ? JSON.parse(init.body) : undefined;
    this.calls.push({ method, path, body });
    if (this.outage !== undefined) return new Response("super-secret-body", { status: this.outage });
    if (this.discountError !== undefined && body?.discount_id !== undefined) {
      const { status, code } = this.discountError;
      return Response.json({ error: { type: "request_error", code, detail: "super-secret-body" } }, { status });
    }
    if (method === "POST" && path === "/transactions") {
      const id = `txn_fake${this.transactions.size + 1}`;
      this.transactions.set(id, {
        status: "ready",
        priceIds: (body.items as { price_id: string }[]).map((item) => item.price_id),
        discountId: body.discount_id ?? null,
      });
      return this.view(id);
    }
    const id = /^\/transactions\/(txn_[A-Za-z0-9]+)$/.exec(path)?.[1];
    const transaction = id === undefined ? undefined : this.transactions.get(id);
    if (id === undefined || transaction === undefined) {
      return Response.json({ error: { type: "request_error", code: "not_found", detail: `Entity ${String(id)} not found` } }, { status: 404 });
    }
    if (method === "PATCH") transaction.discountId = body.discount_id;
    return this.view(id);
  }

  private view(id: string): Response {
    const transaction = this.transactions.get(id);
    if (transaction === undefined) throw new Error("no such transaction");
    return Response.json({
      data: {
        id,
        status: transaction.status,
        customer_id: null,
        subscription_id: null,
        discount_id: transaction.discountId,
        items: transaction.priceIds.map((priceId) => ({ price: { id: priceId }, quantity: 1 })),
        checkout: { url: `https://mutescroll.xyz/checkout?_ptxn=${id}` },
      },
    });
  }
}
