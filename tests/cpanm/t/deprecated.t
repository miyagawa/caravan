use strict;
use Test::More;
use Bead::Test::Cpanm;

plan skip_all => "needs 5.12" unless $] >= 5.012;

run_L "Task::Deprecations::5_12";
like last_build_log, qr/installed Class-ISA/;

done_testing;

