# bead: `bead exec` in a copy of a project uses the copy's own local/, not the local/ of
# the directory the project was installed in (env.json's recorded `base`)
use strict;
use Test::More;
use File::Temp ();
use Capture::Tiny qw(capture);
use File::pushd ();
use Path::Tiny ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $src = File::Temp::tempdir(CLEANUP => 1);
my $dir = "$src/Bead-Copied-0.01";
system("mkdir", "-p", "$dir/lib/Bead") == 0 or die;
Path::Tiny->new("$dir/lib/Bead/Copied.pm")->spew("package Bead::Copied;\nour \$VERSION = '0.01';\n1;\n");
Path::Tiny->new("$dir/Makefile.PL")->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Bead::Copied', VERSION => '0.01');\n");
system("tar", "czf", "$dir.tar.gz", "-C", $src, "Bead-Copied-0.01") == 0 or die;

my $app = cli(clean => 1);
$app->write_cpanfile("requires 'Bead::Copied', url => 'file://$dir.tar.gz';\n");
$app->cmd_ok($bead, "install", "--local");
ok -e $app->dir->child("local/lib/perl5/Bead/Copied.pm"), "local/ is rolled out";

# a second checkout: the project's files, its .bead/ and its local/
my $copy = Path::Tiny->tempdir(CLEANUP => 1);
system("cp", "-R", map($app->dir->child($_)->stringify, qw(cpanfile cpanfile.snapshot .bead local)), "$copy/") == 0 or die;

my %env = $app->_env;
my ($out, $err, $code) = do {
    local @ENV{keys %env} = values %env;
    my $pushd = File::pushd::pushd("$copy");
    capture { system($bead, "exec", "perl", "-e", 'print "$ENV{PERL5LIB}\n$ENV{PATH}\n"') };
};
is $code, 0, "bead exec runs in the copy" or diag $err;
my $orig = $app->dir->realpath;
my $plain = $app->dir;
unlike $out, qr{(?:\Q$orig\E|\Q$plain\E)/local/}, "PERL5LIB and PATH don't name the original project's local/";

done_testing;
