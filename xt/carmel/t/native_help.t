# bead: every native command has help, outside a project too (PER-18)
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $app = cli();

for my $cmd (qw(install add remove update diff test-deps list tree show exec run)) {
    $app->cmd_ok($bead, $cmd, "--help");
    like $app->stdout, qr/^Usage: bead \Q$cmd\E\b/m, "$cmd --help";
    my $help = $app->stdout;
    $app->cmd_ok($bead, "help", $cmd);
    is $app->stdout, $help, "bead help $cmd says the same";
}

done_testing;
