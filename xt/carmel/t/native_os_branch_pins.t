# bead: a cpanfile that branches on $^O keeps the snapshot entries another OS needs (PER-47).
# On this machine `if ($^O eq 'MSWin32') { requires ... }` requires nothing, which reads the same
# as a removed line; the entry stays while the cpanfile still requires it on some OS.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
my $bead = Bead::XT::bead_bin();
my $other = $^O eq 'MSWin32' ? 'linux' : 'MSWin32';

my $app = cli(clean => 1);
my $snapfile = $app->dir->child('cpanfile.snapshot');
$app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Class::Method::Modifiers';\n");
$app->cmd_ok($bead, "install");
like $snapfile->slurp, qr/^  Class-Method-Modifiers-/m, "Class-Method-Modifiers is pinned";

$app->write_cpanfile("requires 'Try::Tiny';\nif (\$^O eq '$other') { requires 'Class::Method::Modifiers' }\n");
for my $run (1, 2) {
    $app->cmd_ok($bead, "install");
    like $snapfile->slurp, qr/^  Class-Method-Modifiers-/m, "run $run: kept, $other requires it";
}

$app->write_cpanfile("requires 'Try::Tiny';\nosname '$other', sub { on test => sub { requires 'Class::Method::Modifiers' } };\n");
$app->cmd_ok($bead, "install");
like $snapfile->slurp, qr/^  Class-Method-Modifiers-/m, "kept: an osname block, in the test phase";

$app->cmd_ok($bead, "install", "--frozen");

# no OS requires it now: it goes
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->cmd_ok($bead, "install");
unlike $snapfile->slurp, qr/Class-Method-Modifiers/, "a requirement removed for every OS lets it go";

done_testing;
