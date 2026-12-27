# bead: cpanfile features, as uv treats extras. cpanfile.snapshot pins every feature's
# requirements; bead install puts only the chosen ones on @INC: --feature NAME,
# --all-features. bead update (add, remove...) keeps the last install's choice; a plain
# bead install drops it. Carmel has no features: bead install ignored them before.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';


my $app = cli(clean => 1);
$app->write_cpanfile(<<'CF');
requires 'Try::Tiny';
feature 'tf', 'Test::Fatal' => sub {
    requires 'Test::Fatal';
};
CF
my $snap = sub { $app->dir->child('cpanfile.snapshot')->slurp };
my $has = sub {
    $app->run("exec", "perl", "-e", 'print eval { require Test::Fatal; 1 } ? "yes" : "no"');
    $app->stdout;
};

$app->run_ok("install");
like $snap->(), qr/^  Test-Fatal-/m, "the snapshot pins the feature";
is $has->(), "no", "but it isn't installed";

$app->run_ok("install", "--feature", "tf");
is $has->(), "yes", "--feature tf";

$app->run_ok("update");
is $has->(), "yes", "bead update keeps it";

$app->run_ok("install");
is $has->(), "no", "a plain bead install drops it";

$app->run_ok("install", "--all-features");
is $has->(), "yes", "--all-features";

$app->run("install", "--feature", "nope");
isnt $app->exit_code, 0, "an unknown feature";
like $app->stderr, qr/^error: the cpanfile has no feature .nope. \(its features: tf\)$/m, "in the main CLI's style" or diag $app->stderr;

done_testing;
