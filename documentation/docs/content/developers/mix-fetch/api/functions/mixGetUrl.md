[**@nymproject/mix-fetch**](../globals.md) • **Docs**

***

[@nymproject/mix-fetch](../globals.md) / mixGetUrl

# Function: mixGetUrl()

> **mixGetUrl**(`req`, `cancel`?): `Promise`\<[`EthersGetUrlResponse`](../interfaces/EthersGetUrlResponse.md)\>

An ethers v6 `getUrlFunc` that sends the request through the mixnet. Applies the
request's `timeout` and ethers' cancel signal, and refuses credentials over plain HTTP
unless `allowInsecureAuthentication` is set, as ethers' own transport does. Redirects
are followed inside the tunnel: ethers makes a new request for a redirect, and that
request does not keep a `getUrlFunc` set on the first one. ethers itself handles retries and throttling.
The types are structural, so this package does not depend on ethers.

```ts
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

[mix-fetch/src/index.ts:102](https://github.com/nymtech/nym/blob/develop/sdk/typescript/packages/mix-fetch/src/index.ts#L102)
