[**@nymproject/mix-fetch**](../globals.md) • **Docs**

***

[@nymproject/mix-fetch](../globals.md) / createMixFetch

# Function: createMixFetch()

> **createMixFetch**(`opts`?): `Promise`\<(`input`, `init`?) => `Promise`\<`Response`\>\>

Convenience: set up the tunnel and return a fetch-bound function. Equivalent
to `await setupMixTunnel(opts); return mixFetch;`. Safe to call multiple
times; the underlying tunnel is a singleton.

## Parameters

• **opts?**: [`SetupMixTunnelOpts`](../interfaces/SetupMixTunnelOpts.md)

## Returns

`Promise`\<(`input`, `init`?) => `Promise`\<`Response`\>\>

## Source

[mix-fetch/src/index.ts:133](https://github.com/nymtech/nym/blob/develop/sdk/typescript/packages/mix-fetch/src/index.ts#L133)
