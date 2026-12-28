# caravan cpanm runs a dist's tests, as cpanm does: one whose tests fail isn't installed, and
# -f installs it anyway (caravan lib install -t, and --reinstall -t -f)
use strict;
use Test::More;
use Config;
use File::Path ();
use Caravan::Test::Cpanm;
site_perl_required();

$ENV{TEST} = 1;
# its install record in the (scratch) perl's site library, from an earlier run removed
my $record = "$Config{sitearchexp}/.meta/TestFail-0.1";
File::Path::remove_tree($record);
my $listed = sub { -e "$record/install.json" };

my(undef, $err, $exit) = run "./testdist/TestFail/";
isnt $exit, 0, "the tests fail: the install fails";
ok !$listed->(), "and TestFail isn't installed";

(undef, $err, $exit) = run "-f", "./testdist/TestFail/";
is $exit, 0, "-f: it installs although its tests fail" or diag $err;
ok $listed->(), "TestFail is in the site library";
like last_build_log, qr/^Building and testing TestFail-/m, "its tests ran";

chdir "testdist/TestFail";
system "make distclean";

done_testing;
