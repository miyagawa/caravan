# bead: `bead install -L DIR` copies the runtime requirements only, as `carmel rollout`
# does; --with-test and --with-develop add those phases. The install still builds every
# phase, and bead exec still finds the test and develop modules next to a rolled-out local/.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli();
$app->cmd_ok("git", "init", "-q", ".");
$app->write_cpanfile(<<'CF');
requires 'Try::Tiny';
on test => sub {
    requires 'Hash::MultiValue';
};
on develop => sub {
    requires 'Class::Accessor::Lite';
};
CF

my %pm = (runtime => 'Try/Tiny.pm', test => 'Hash/MultiValue.pm', develop => 'Class/Accessor/Lite.pm');
my $in = sub {
    my $dir = shift;
    join ",", grep { $app->dir->child("$dir/lib/perl5/$pm{$_}")->exists } qw(runtime test develop);
};

$app->cmd_ok($bead, "install");
my $snap = $app->dir->child('cpanfile.snapshot')->slurp;
like $snap, qr/^  $_-/m, "the snapshot pins $_" for qw(Try-Tiny Hash-MultiValue Class-Accessor-Lite);

$app->cmd_ok($bead, "install", "--frozen", "-L", "local");
is $in->("local"), "runtime", "install --frozen -L local: runtime requirements only";

$app->cmd($bead, "exec", "perl", "-e", 'print join ",", map { eval "require $_; 1" ? "yes" : "no" } qw(Try::Tiny Hash::MultiValue Class::Accessor::Lite)');
is $app->stdout, "yes,yes,yes", "bead exec still has the test and develop modules" or diag $app->stderr;

$app->cmd_ok($bead, "install", "--frozen", "-L", "local", "--with-test");
is $in->("local"), "runtime,test", "--with-test adds the test requirements";

$app->cmd_ok($bead, "install", "--frozen", "-L", "local", "--with-develop");
is $in->("local"), "runtime,develop", "--with-develop adds the develop requirements";

$app->cmd_ok($bead, "install", "-L", "extlib", "--with-test", "--with-develop");
is $in->("extlib"), "runtime,test,develop", "both: every phase, as Carton's local/";

# a later install keeps local/ in sync, with the runtime requirements
$app->cmd_ok($bead, "install");
is $in->("local"), "runtime", "a later bead install re-syncs local/ to the runtime phase";

done_testing;
