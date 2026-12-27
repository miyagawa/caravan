# bead: a cpanfile feature named like a phase (`feature 'test'`) is not the test phase
# (PER-189). Leaving the feature out keeps the test phase on @INC, and choosing the feature
# puts its runtime requirements into local/ without --with-test. The install's summary marks
# a dist pinned only for the feature it didn't choose.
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
feature 'test', 'a feature named test' => sub {
    requires 'Class::Accessor::Lite';
};
CF

my %pm = (runtime => 'Try/Tiny.pm', phase => 'Hash/MultiValue.pm', feature => 'Class/Accessor/Lite.pm');
my $in = sub {
    my $dir = shift;
    join ",", grep { $app->dir->child("$dir/lib/perl5/$pm{$_}")->exists } qw(runtime phase feature);
};
my $exec = sub {
    $app->cmd($bead, "exec", "perl", "-e", 'print join ",", map { eval "require $_; 1" ? "yes" : "no" } qw(Try::Tiny Hash::MultiValue Class::Accessor::Lite)');
    $app->stdout;
};

$app->cmd_ok($bead, "install");
my $said = $app->stderr;
is $exec->(), "yes,yes,no", "the feature isn't chosen; the test phase is still on \@INC";
like $said, qr/^ \+ Class-Accessor-Lite \S+ \(feature test, not selected\)$/m, "the summary says the feature's dist isn't on \@INC" or diag $said;
like $said, qr/^ \+ Hash-MultiValue \S+$/m, "... and not a test phase one's";
like $said, qr/^ \+ Try-Tiny \S+$/m;

$app->cmd_ok($bead, "install", "--feature", "test", "--local");
is $in->("local"), "runtime,feature", "--feature test: its requirements go into local/, the test phase doesn't";

$app->cmd_ok($bead, "install", "--local", "--with-test");
is $in->("local"), "runtime,phase", "--with-test: the test phase, not the feature";

done_testing;
