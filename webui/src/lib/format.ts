import { timestampDate, type Timestamp } from '@bufbuild/protobuf/wkt';

const dateTime = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

/** A point in time in the reader's zone; empty if there is none. */
export function when(t: Timestamp | undefined): string {
	return t ? dateTime.format(timestampDate(t)) : '';
}

const date = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeZone: 'UTC' });

/** A day the server names as YYYY-MM-DD, whatever the reader's zone. */
export function day(ymd: string): string {
	return ymd ? date.format(new Date(ymd)) : '';
}

/** A number of bytes as people read it. */
export function size(n: bigint | number): string {
	const b = Number(n);
	if (b < 1024) return `${b} B`;
	if (b < 1 << 20) return `${Math.round(b / 1024)} KB`;
	return b < 2 ** 30 ? `${(b / 2 ** 20).toFixed(1)} MB` : `${(b / 2 ** 30).toFixed(1)} GB`;
}
