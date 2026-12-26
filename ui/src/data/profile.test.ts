import { describe, expect, test } from "vitest"
import { merge, readState, signOutAt } from "./owner"
import { saveProfile } from "./send"
import { formats, supportedLocale } from "@/lib/locale"

const order = { order: ["demo"], login: null, at: null, seq: 0 }
const state = (over: Record<string, unknown> = {}) => readState({ can_write: false, login: "guest", answers: {}, order, can_undo: false, ...over })
const profile = { name: "Gee", colours: "dark", order: ["lab", "demo"], seq: 4 }

describe("the profile of who is signed in", () => {
  test("is read with the reader's projects and the sign-out address", () => {
    const read = state({ profile, reader: { projects: ["demo", "lab"] }, sign_out: "https://auth.example.invalid/logout" })
    expect(read.profile).toEqual(profile)
    expect(read.reader).toEqual(["demo", "lab"])
    expect(read.signOut).toBe("https://auth.example.invalid/logout")
  })

  test("is absent where the service names none, and unknown colours follow the system", () => {
    const plain = state()
    expect([plain.profile, plain.reader, plain.signOut]).toEqual([undefined, undefined, undefined])
    expect(state({ profile: { ...profile, colours: "pink" } }).profile?.colours).toBe("system")
  })

  test("is not replaced by an older one of a late read", () => {
    const held = state({ profile })
    const late = state({ profile: { ...profile, name: "old", seq: 2 } })
    expect(merge(held, late).profile?.name).toBe("Gee")
    expect(merge(late, held).profile?.name).toBe("Gee")
  })

  test("a stored language formats numbers and timestamps for the signed-in profile", () => {
    const read = state({ profile: { ...profile, language: "de-DE" } })
    const local = formats(supportedLocale(read.profile?.language ?? null))
    expect(local.number(12345.6)).toBe("12.345,6")
    expect(local.measure(12345.678)).toBe("12.345,68")
    expect(local.date("2030-01-02")).toBe("02.01.2030")
    expect(local.duration(1000 * 86400)).toBe("1.000 days")
    expect(local.time("2030-01-02T11:59:00Z")).toBe("02.01.2030, 11:59 UTC")
    expect(supportedLocale("de_DE")).toBeUndefined()
  })

  test("leaves no project taken back in an order that is held", () => {
    const reader = (projects: string[], seq: number) => state({ reader: { projects }, order: { order: projects, login: null, at: null, seq } })
    const held = reader(["lab", "demo"], 4)
    expect(merge(held, reader(["demo", "tools"], 0)).order.order).toEqual(["demo", "tools"])
    expect(merge(held, reader(["tools"], 0)).order.order).toEqual(["tools"])
  })

  test("is saved on the path of its own", async () => {
    const sent: [string, unknown][] = []
    const get = async (url: string, init?: RequestInit) => {
      sent.push([url, JSON.parse(String(init?.body))])
      return new Response(JSON.stringify({ saved: true, login: "guest", at: "2030-01-02T10:00:00Z", seq: 5, to: null, delivery: "unconfirmed", value: {} }))
    }
    const request = { request_id: "00000000-0000-4000-8000-000000000001", name: "Gee", colours: "light" as const, order: [], replaces: 4 }
    expect((await saveProfile(request, { get })).kind).toBe("saved")
    expect(sent).toEqual([["/next/api/profile", request]])
  })

  test("the sign-out address comes back to the page", () => {
    expect(signOutAt("https://auth.example.invalid/logout", "https://plan.example.invalid/#/now")).toBe(
      "https://auth.example.invalid/logout?rd=https%3A%2F%2Fplan.example.invalid%2F%23%2Fnow",
    )
    expect(signOutAt("https://auth.example.invalid/logout?x=1", "https://plan.example.invalid/")).toContain("x=1&rd=")
  })
})
