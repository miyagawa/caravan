# bead: `bead add` looks up each module it's given before it touches the cpanfile. A name no
# index has fails the add with nothing written (no cpanfile edit, no new project), and the
# error says where it was looked for.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Bead::Test::Web;

my $bead = Bead::Test::bead_bin();
my $web = Bead::Test::Web->new;
$web->release('Bead-Test-Known', '1.0');
local $ENV{BEAD_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

my $app = cli(clean => 1);
my $cpanfile = "mirror '$mirror';\nrequires 'Bead::Test::Known';\n";
$app->write_cpanfile($cpanfile);
$app->cmd($bead, "add", "Bead::Test::Knwn", "Bead::Test::Known");
isnt $app->exit_code, 0, "a name no index has fails the add";
like $app->stderr, qr/^error: Bead::Test::Knwn isn't on \S[^;]*$/m, "the name no index has" or diag $app->stderr;
unlike $app->stderr, qr/did you mean/, "no suggestion";
unlike $app->stdout . $app->stderr, qr/Adding|Restored/, "the cpanfile isn't touched" or diag $app->stdout, $app->stderr;
is $app->dir->child('cpanfile')->slurp, $cpanfile, "... and unchanged";

# outside a project: no project is started for it
my $new = cli(clean => 1);
$new->dir->child('cpanfile')->remove if $new->dir->child('cpanfile')->exists;
$new->cmd($bead, "add", "Bead::Test::Knwn");
isnt $new->exit_code, 0;
like $new->stderr, qr/^error: Bead::Test::Knwn isn't on /m or diag $new->stderr;
unlike $new->stdout . $new->stderr, qr/Created|Removed/, "no project started" or diag $new->stdout, $new->stderr;
ok !$new->dir->child('cpanfile')->exists, "... no cpanfile";

done_testing;
