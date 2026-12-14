[**@nymproject/mix-fetch**](../globals.md) • **Docs**

***

[@nymproject/mix-fetch](../globals.md) / mixFetch

# Function: mixFetch()

> **mixFetch**(`input`, `init`?): `Promise`\<`Response`\>

Fetch over the mixnet. Takes the same arguments as `fetch()` and returns a `Response`.

Requires the tunnel to be up: call `setupMixTunnel(opts)` first, or use
`createMixFetch(opts)` to combine setup + fetch.

Only `method`, `headers`, `body` and `redirect` reach the network. An abort `signal`
rejects the returned promise. If it aborts before the request is sent, the request is
not sent; after that, the request inside the tunnel still runs to completion.
`Accept-Encoding` is always `identity`, whatever the caller sets.

## Parameters

• **input**: [`MixFetchInput`](../type-aliases/MixFetchInput.md)

• **init?**: `RequestInit`

## Returns

`Promise`\<`Response`\>

## Source

[mix-fetch/src/index.ts:45](https://github.com/nymtech/nym/blob/develop/sdk/typescript/packages/mix-fetch/src/index.ts#L45)
