# caravan: `caravan install --local` copies the runtime requirements only, as `carmel rollout`
# does; --with-test and --with-develop add those phases. The install still builds every
# phase, and caravan exec still finds the test and develop modules next to a rolled-out local/.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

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

$app->run_ok("install");
my $snap = $app->dir->child('cpanfile.snapshot')->slurp;
like $snap, qr/^  $_-/m, "the snapshot pins $_" for qw(Try-Tiny Hash-MultiValue Class-Accessor-Lite);

$app->run_ok("install", "--frozen", "--local");
is $in->("local"), "runtime", "install --frozen --local: runtime requirements only";

$app->run("exec", "perl", "-e", 'print join ",", map { eval "require $_; 1" ? "yes" : "no" } qw(Try::Tiny Hash::MultiValue Class::Accessor::Lite)');
is $app->stdout, "yes,yes,yes", "caravan exec still has the test and develop modules" or diag $app->stderr;

$app->run_ok("install", "--frozen", "--local", "--with-test");
is $in->("local"), "runtime,test", "--with-test adds the test requirements";

$app->run_ok("install", "--frozen", "--local", "--with-develop");
is $in->("local"), "runtime,develop", "--with-develop adds the develop requirements";

$app->run_ok("install", "--local", "--with-test", "--with-develop");
is $in->("local"), "runtime,test,develop", "both: every phase, as Carton's local/";

# a later install keeps local/ in sync, with the runtime requirements
$app->run_ok("install");
is $in->("local"), "runtime", "a later caravan install re-syncs local/ to the runtime phase";

# Carton's `install --without develop` (from xt/cli/without.t) is a plain --local: the develop
# requirement is pinned and on caravan exec's @INC at its version, and local/ leaves it out
my $dev = cli();
$dev->cmd_ok("git", "init", "-q", ".");
$dev->write_cpanfile("requires 'Try::Tiny';\n\non 'develop' => sub {\n  requires 'Hash::MultiValue', '== 0.14';\n};\n");
$dev->run_ok("install");
like $dev->dir->child('cpanfile.snapshot')->slurp, qr/^  Hash-MultiValue-0\.14$/m, "the snapshot pins the develop requirement's 0.14";
like $dev->dir->child('cpanfile.snapshot')->slurp, qr/^  Try-Tiny-/m, "and Try::Tiny";
$dev->run_ok("list");
like $dev->stdout, qr/^Try::Tiny \(/m, "list has Try::Tiny";
like $dev->stdout, qr/^Hash::MultiValue \(0\.14\)$/m, "and the develop requirement" or diag $dev->stdout;
$dev->run_ok("exec", "perl", "-MHash::MultiValue", "-e", 'print $Hash::MultiValue::VERSION');
is $dev->stdout, "0.14", "caravan exec loads Hash::MultiValue 0.14";
$dev->run_ok("install", "--local");
ok $dev->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "install --local: Try::Tiny in local/";
ok !$dev->dir->child('local/lib/perl5/Hash/MultiValue.pm')->exists, "... and not the develop requirement";
$dev->cmd("perl", "-Ilocal/lib/perl5", "-MTry::Tiny", "-e", 'print eval { require Hash::MultiValue; $Hash::MultiValue::VERSION } // "none"');
is $dev->exit_code, 0, "perl -Ilocal/lib/perl5 loads Try::Tiny" or diag $dev->stderr;
isnt $dev->stdout, "0.14", "... and not Hash::MultiValue 0.14 (a site perl may have another)";

done_testing;
