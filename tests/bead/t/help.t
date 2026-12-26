# bead: every main CLI command has help, outside a project too (PER-18)
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';


my $bead = Bead::Test::bead_bin();
my $app = cli();

for my $cmd (qw(install add remove update diff test-deps list tree show exec run)) {
    $app->cmd_ok($bead, $cmd, "--help");
    like $app->stdout, qr/^Usage: bead \Q$cmd\E\b/m, "$cmd --help";
    my $help = $app->stdout;
    $app->cmd_ok($bead, "help", $cmd);
    is $app->stdout, $help, "bead help $cmd says the same";
}

# PER-189: install's help says what --local keeps and what it doesn't
$app->cmd_ok($bead, "install", "--help");
like $app->stdout, qr/aren't remembered: a later bead install copies the runtime requirements again/, "--with-test isn't remembered";
like $app->stdout, qr/files you add there by hand are lost/, "local/ is bead's";
like $app->stdout, qr/^\s+--local\b/m, "--local is listed";
unlike $app->stdout, qr/--rollout|--local-lib|^\s+-L\b/m, "and -L DIR isn't (PER-207)";

done_testing;
