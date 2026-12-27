# bead: cpanfile features, as uv treats extras. cpanfile.snapshot pins every feature's
# requirements; bead install puts only the chosen ones on @INC: --feature NAME,
# --all-features. bead update (add, remove...) keeps the last install's choice; a plain
# bead install drops it. Carmel has no features: bead install ignored them before.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();

my $app = cli(clean => 1);
$app->write_cpanfile(<<'CF');
requires 'Try::Tiny';
feature 'tf', 'Test::Fatal' => sub {
    requires 'Test::Fatal';
};
CF
my $snap = sub { $app->dir->child('cpanfile.snapshot')->slurp };
my $has = sub {
    $app->cmd($bead, "exec", "perl", "-e", 'print eval { require Test::Fatal; 1 } ? "yes" : "no"');
    $app->stdout;
};

$app->cmd_ok($bead, "install");
like $snap->(), qr/^  Test-Fatal-/m, "the snapshot pins the feature";
is $has->(), "no", "but it isn't installed";

$app->cmd_ok($bead, "install", "--feature", "tf");
is $has->(), "yes", "--feature tf";

$app->cmd_ok($bead, "update");
is $has->(), "yes", "bead update keeps it";

$app->cmd_ok($bead, "install");
is $has->(), "no", "a plain bead install drops it";

$app->cmd_ok($bead, "install", "--all-features");
is $has->(), "yes", "--all-features";

$app->cmd($bead, "install", "--feature", "nope");
isnt $app->exit_code, 0, "an unknown feature";
like $app->stderr, qr/^error: the cpanfile has no feature .nope. \(its features: tf\)$/m, "in the main CLI's style" or diag $app->stderr;

done_testing;
