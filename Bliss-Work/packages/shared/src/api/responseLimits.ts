/** The messaging store caps this list at 500 peers. A 256 KiB budget leaves
 *  over 500 bytes per row for the bounded username/display-name fields. */
export const MAX_INBOX_PEERS = 500;
export const MAX_INBOX_PEER_RESPONSE_BYTES = 256 * 1024;

/** InboxOverview adds a user email/name to each peer; 2 MiB allows over 4 KiB
 *  per row while retaining the same 500-peer contract. */
export const MAX_GRAPHQL_INBOX_RESPONSE_BYTES = 2 * 1024 * 1024;
/** UsersByIds has the same row fields and the gateway caps its id argument at 500. */
export const MAX_GRAPHQL_USER_LOOKUP_ROWS = 500;
export const MAX_GRAPHQL_USER_LOOKUP_RESPONSE_BYTES = 2 * 1024 * 1024;

/** The auth-service lookup accepts at most 200 IDs. Its DTO can include an
 *  avatar URL up to 500,000 characters, so 100 MiB preserves that maximum. */
export const MAX_USER_LOOKUP_ROWS = 200;
export const MAX_USER_LOOKUP_RESPONSE_BYTES = 100 * 1024 * 1024;
/** UserDTO roles come from the two-role enum and unique membership role rows. */
export const MAX_USER_ROLES = 2;

/** The auth directory endpoint clamps its page size to 5,000 rows. */
export const MAX_AUTH_DIRECTORY_ROWS = 5_000;
