// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

// Where a failure of the library itself is reported.
const ISSUES = 'https://github.com/donislawdev/ChronoMock/issues';

// ChronomockError is a request the library refused, with the key a program can match on and the
// library's own sentence as the message. The keys are the ones the Chrono Mock command line ends its
// refusals with: request.invalid for a request that cannot be read, a calc.* key for a value the
// calculator cannot use, and request.unanswered for a failure of the library, which is a bug.
class ChronomockError extends Error {
  constructor(key, message, options) {
    super(message, options);
    this.name = 'ChronomockError';
    this.key = key;
  }
}

// unanswered is the library failing to answer at all - never something a request can cause, so the
// sentence says where to report it.
function unanswered(what, cause) {
  return new ChronomockError('request.unanswered',
    `chronomock ${what} - this is a bug in chronomock, please report it at ${ISSUES}`, { cause });
}

module.exports = { ChronomockError, unanswered };
