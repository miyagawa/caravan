# bead: a build from an archive that's no CPAN release (a cpanfile `url`, a URL or a file on
# the command line) records the archive's sha256. When the archive at the same URL or path
# has other bytes, it's built again and replaces the old build; the first build stayed
# for good (PER-150).
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;

# the same name and version each time: only the bytes differ
sub archive {
    my ($says) = @_;
    my $root = $dir->child("build/Uc-Dist-0.01");
    $root->child('lib/Bead/Test')->mkpath;
    $root->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::Uc", VERSION_FROM => "lib/Bead/Test/Uc.pm");\n});
    $root->child('lib/Bead/Test/Uc.pm')->spew(qq{package Bead::Test::Uc;\nour \$VERSION = "0.01";\nsub says { "$says" }\n1;\n});
    $dir->child('vendor')->mkpath;
    system("tar", "-C", $dir->child('build'), "-czf", $dir->child("vendor/Uc-Dist-0.01.tar.gz"), "Uc-Dist-0.01") == 0 or die;
}
my $says = sub {
    $app->cmd($bead, "exec", "perl", "-MBead::Test::Uc", "-e", 'print Bead::Test::Uc->says');
    $app->stdout;
};

archive("one");
$app->write_cpanfile("requires 'Bead::Test::Uc', url => 'file:vendor/Uc-Dist-0.01.tar.gz';\n");
$app->cmd_ok($bead, "install");
is $says->(), "one";
$app->cmd_ok($bead, "install");
like $app->stdout . $app->stderr, qr/all reused|^Up to date/m, "the same archive isn't built again" or diag $app->stdout, $app->stderr;

archive("two");
$app->cmd_ok($bead, "install");
is $says->(), "two", "a cpanfile url's archive with other bytes is built again";
$app->cmd_ok($bead, "install");
like $app->stdout . $app->stderr, qr/all reused|^Up to date/m, "once";

# as a URL on the command line: each install downloads it, and the build that's kept is the
# one of the bytes downloaded
my $url = "file://" . $dir->child("vendor/Uc-Dist-0.01.tar.gz")->realpath;
my $lib = sub {
    my $to = shift;
    $app->cmd($bead, "cpm", "install", "-L", $to, $url);
    is $app->exit_code, 0, "cpm install -L $to URL" or diag $app->stdout, $app->stderr;
    $dir->child("$to/lib/perl5/Bead/Test/Uc.pm")->slurp;
};
like $lib->("lib1"), qr/"two"/;
archive("three");
like $lib->("lib2"), qr/"three"/, "a URL's archive with other bytes replaces its build";
like $lib->("lib3"), qr/"three"/, "and the same bytes keep it";

done_testing;
