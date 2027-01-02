-- When a lead whose mailbox sent an out-of-office reply is back. Their sequence goes on from then (mail::ANSWERED).
alter table leads add column away_until timestamptz;
