[**@nymproject/mix-fetch**](../globals.md) • **Docs**

***

[@nymproject/mix-fetch](../globals.md) / EthersFetchRequest

# Interface: EthersFetchRequest

The parts of an ethers v6 `FetchRequest` that `mixGetUrl` reads.

## Properties

### url

> **url**: `string`

#### Source

[mix-fetch/src/index.ts:61](https://github.com/nymtech/nym/blob/develop/sdk/typescript/packages/mix-fetch/src/index.ts#L61)

***

### method

> **method**: `string`

#### Source

[mix-fetch/src/index.ts:62](https://github.com/nymtech/nym/blob/develop/sdk/typescript/packages/mix-fetch/src/index.ts#L62)

***

### headers

> **headers**: `Record`\<`string`, `string`\>

#### Source

[mix-fetch/src/index.ts:63](https://github.com/nymtech/nym/blob/develop/sdk/typescript/packages/mix-fetch/src/index.ts#L63)

***

### body

> **body**: `null` \| `Uint8Array`

#### Source

[mix-fetch/src/index.ts:64](https://github.com/nymtech/nym/blob/develop/sdk/typescript/packages/mix-fetch/src/index.ts#L64)

***

### timeout

> **timeout**: `number`

#### Source

[mix-fetch/src/index.ts:65](https://github.com/nymtech/nym/blob/develop/sdk/typescript/packages/mix-fetch/src/index.ts#L65)

***

### credentials?

> `optional` **credentials**: `null` \| `string`

Set when the request has `Authorization` credentials.

#### Source

[mix-fetch/src/index.ts:67](https://github.com/nymtech/nym/blob/develop/sdk/typescript/packages/mix-fetch/src/index.ts#L67)

***

### allowInsecureAuthentication?

> `optional` **allowInsecureAuthentication**: `boolean`

Allows `credentials` over plain HTTP.

#### Source

[mix-fetch/src/index.ts:69](https://github.com/nymtech/nym/blob/develop/sdk/typescript/packages/mix-fetch/src/index.ts#L69)
