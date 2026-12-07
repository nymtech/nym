[**@nymproject/mix-fetch**](../globals.md) • **Docs**

***

[@nymproject/mix-fetch](../globals.md) / mixGetUrl

# Function: mixGetUrl()

> **mixGetUrl**(`req`, `cancel`?): `Promise`\<[`EthersGetUrlResponse`](../interfaces/EthersGetUrlResponse.md)\>

An ethers v6 `getUrlFunc` that sends the request through the mixnet. Applies the
request's `timeout` and ethers' cancel signal, and refuses credentials set with
`setCredentials()` over plain HTTP unless `allowInsecureAuthentication` is set, as
ethers' own transport does. An `Authorization` header set with `setHeader()` is not
checked and is sent over plain HTTP. Redirects
are followed inside the tunnel: ethers makes a new request for a redirect, and that
request does not keep a `getUrlFunc` set on the first one. ethers itself handles retries and throttling.
The types are structural, so this package does not depend on ethers.

Requires the tunnel to be up: call [`setupMixTunnel`](setupMixTunnel.md) first.

```ts
await setupMixTunnel();
const request = new FetchRequest('https://bsc-dataseed.bnbchain.org');
request.getUrlFunc = mixGetUrl;
const provider = new JsonRpcProvider(request, 56, { staticNetwork: true });
```

Or, for every ethers request in the process: `FetchRequest.registerGetUrl(mixGetUrl)`.

## Parameters

• **req**: [`EthersFetchRequest`](../interfaces/EthersFetchRequest.md)

• **cancel?**: [`EthersCancelSignal`](../interfaces/EthersCancelSignal.md)

## Returns

`Promise`\<[`EthersGetUrlResponse`](../interfaces/EthersGetUrlResponse.md)\>

## Source

[mix-fetch/src/index.ts:108](https://github.com/nymtech/nym/blob/develop/sdk/typescript/packages/mix-fetch/src/index.ts#L108)
