# caravan: `caravan add` looks up each module it's given before it touches the cpanfile. A name no
# index has fails the add with nothing written (no cpanfile edit, no new project), and the
# error says where it was looked for.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;
use Path::Tiny ();

my $web = Caravan::Test::Web->new;
$web->release('Caravan-Test-Known', '1.0');
$web->release('Caravan-Test-Dropped', '1.0');
$web->release('Caravan-Test-Known', '2.0');
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

my $app = cli(clean => 1);
my $cpanfile = "mirror '$mirror';\nrequires 'Caravan::Test::Known';\n";
$app->write_cpanfile($cpanfile);
$app->run("add", "Caravan::Test::Knwn", "Caravan::Test::Known");
isnt $app->exit_code, 0, "a name no index has fails the add";
like $app->stderr, qr/^error: Caravan::Test::Knwn isn't on \S[^;]*$/m, "the name no index has" or diag $app->stderr;
unlike $app->stderr, qr/did you mean/, "no suggestion";
unlike $app->stdout . $app->stderr, qr/Adding|Restored/, "the cpanfile isn't touched" or diag $app->stdout, $app->stderr;
is $app->dir->child('cpanfile')->slurp, $cpanfile, "... and unchanged";
ok !$app->dir->child('.caravan')->exists, "... nor .caravan/ made for the lock";

# what the install would find, the check finds too: a release cpanmetadb knows that the
# mirror's 02packages has dropped, and an older one only the history has
my $packages = $web->dir . "/cpan.metacpan.org/modules/02packages.details.txt.gz";
my $listed = do { open my $fh, "-|", "gzip", "-dc", $packages or die; local $/; <$fh> };
(my $dropped = $listed) =~ s/^Caravan::Test::Dropped .*\n//m;
open my $gz, "|-", "gzip -c > $packages" or die; print $gz $dropped; close $gz or die;
my $pkg = Path::Tiny::path($web->dir, "cpanmetadb.plackperl.org/v1.0/package/Caravan::Test::Dropped"); $pkg->parent->mkpath; $pkg->spew("---\ndistfile: C/CA/CARAVANTEST/Caravan-Test-Dropped-1.0.tar.gz\nversion: 1.0\n");
for my $spec ('Caravan::Test::Dropped', 'Caravan::Test::Dropped@1.0', 'Caravan::Test::Known@1.0') {
    my $old = cli(clean => 1);
    $old->write_cpanfile("mirror '$mirror';\n");
    $old->run("add", $spec);
    is $old->exit_code, 0, "$spec: added, as the install finds it" or diag $old->stderr;
}

# outside a project: no project is started for it
my $new = cli(clean => 1);
$new->dir->child('cpanfile')->remove if $new->dir->child('cpanfile')->exists;
$new->run("add", "Caravan::Test::Knwn");
isnt $new->exit_code, 0;
like $new->stderr, qr/^error: Caravan::Test::Knwn isn't on /m or diag $new->stderr;
unlike $new->stdout . $new->stderr, qr/Created|Removed/, "no project started" or diag $new->stdout, $new->stderr;
ok !$new->dir->child('cpanfile')->exists, "... no cpanfile";

done_testing;
