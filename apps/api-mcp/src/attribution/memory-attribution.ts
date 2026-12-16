import type {
  AttributionData,
  ConversionAggregation,
  ConversionEvent,
  ConversionEventStore,
  UserAttributionRecord,
  UserAttributionStore,
} from "./types.js";

export class MemoryUserAttributionStore implements UserAttributionStore {
  private readonly records = new Map<string, UserAttributionRecord>();

  async get(userId: string): Promise<UserAttributionRecord | undefined> {
    return this.records.get(userId);
  }

  async setFirstTouch(userId: string, data: AttributionData): Promise<void> {
    const existing = this.records.get(userId);
    if (existing !== undefined) return;
    this.records.set(userId, {
      userId,
      firstTouch: data,
      lastTouch: emptyAttribution(),
    });
  }

  async setLastTouch(userId: string, data: AttributionData): Promise<void> {
    const existing = this.records.get(userId);
    if (existing === undefined) {
      this.records.set(userId, {
        userId,
        firstTouch: emptyAttribution(),
        lastTouch: data,
      });
    } else {
      this.records.set(userId, { ...existing, lastTouch: data });
    }
  }
}

export class MemoryConversionEventStore implements ConversionEventStore {
  private readonly events: ConversionEvent[] = [];
  private nextId = 1;

  constructor(private readonly firstChargeTimes: () => ReadonlyMap<string, number> = () => new Map()) {}

  async recordSignup(userId: string, attribution: Omit<AttributionData, "capturedAt">, createdAt: number): Promise<void> {
    this.events.push({
      id: String(this.nextId++),
      userId,
      eventType: "signup",
      attribution,
      amountCents: null,
      currency: null,
      createdAt,
    });
  }

  async recordPurchase(
    userId: string,
    attribution: Omit<AttributionData, "capturedAt">,
    amountCents: number | null,
    currency: string | null,
    createdAt: number,
  ): Promise<void> {
    this.events.push({
      id: String(this.nextId++),
      userId,
      eventType: "purchase",
      attribution,
      amountCents,
      currency,
      createdAt,
    });
  }

  async aggregateByAttribution(startDate: number, endDate: number): Promise<ConversionAggregation[]> {
    const inRange = (at: number): boolean => at >= startDate && at < endDate;
    const grouped = new Map<string, ConversionAggregation>();
    const group = (tags: ConversionEvent["attribution"]): ConversionAggregation => {
      const row = grouped.get(groupKey(tags));
      if (row !== undefined) return row;
      const { utmSource, utmMedium, utmCampaign } = tags;
      return { utmSource, utmMedium, utmCampaign, signupCount: 0, firstTranscriptCount: 0, purchaseCount: 0, totalRevenueCents: 0, currency: null };
    };

    for (const event of this.events.filter((item) => inRange(item.createdAt))) {
      const row = group(event.attribution);
      grouped.set(groupKey(event.attribution), {
        ...row,
        signupCount: row.signupCount + (event.eventType === "signup" ? 1 : 0),
        purchaseCount: row.purchaseCount + (event.eventType === "purchase" ? 1 : 0),
        totalRevenueCents: row.totalRevenueCents + (event.amountCents ?? 0),
        currency: event.currency ?? row.currency,
      });
    }

    const firstCharges = this.firstChargeTimes();
    for (const event of this.events.filter((item) => item.eventType === "signup")) {
      const at = firstCharges.get(event.userId);
      if (at === undefined || !inRange(at)) continue;
      const row = group(event.attribution);
      grouped.set(groupKey(event.attribution), { ...row, firstTranscriptCount: row.firstTranscriptCount + 1 });
    }

    return Array.from(grouped.values()).sort((a, b) => b.purchaseCount - a.purchaseCount || b.signupCount - a.signupCount);
  }
}

function groupKey(tags: ConversionEvent["attribution"]): string {
  return `${tags.utmSource ?? ""}|${tags.utmMedium ?? ""}|${tags.utmCampaign ?? ""}`;
}

function emptyAttribution(): AttributionData {
  return {
    utmSource: null,
    utmMedium: null,
    utmCampaign: null,
    utmContent: null,
    utmTerm: null,
    referrerHost: null,
    landingPath: null,
    capturedAt: null,
  };
}
