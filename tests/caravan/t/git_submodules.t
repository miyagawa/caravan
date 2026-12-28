# caravan: a git source's submodules are checked out, recursively, at the commits the
# checked-out ref pins (cpanminus PR #475): the main CLI's cpanfile `git =>` and
# `caravan cpanm`'s git URL targets.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

plan skip_all => "no git" unless `git --version` =~ /git/;

# local-path submodules are off by default since git 2.38.1; the test repos are local
local $ENV{GIT_CONFIG_COUNT} = 1;
local $ENV{GIT_CONFIG_KEY_0} = "protocol.file.allow";
local $ENV{GIT_CONFIG_VALUE_0} = "always";
delete local $ENV{PERL_CPANM_OPT};

my $app = cli();
my $root = $app->dir;

sub git {
    my $dir = shift;
    system("git", "-C", "$dir", "-c", "user.name=t", "-c", "user.email=t\@t", @_) == 0 or die "git @_ failed";
}

# a submodule of the submodule
my $deep = $root->child('Deep.git');
$deep->mkpath;
$deep->child('Deep.pm')->spew(qq{package Caravan::Test::Gsm::Part::Deep;\nour \$VERSION = "1";\n1;\n});
git($deep, "init", "-q");
git($deep, "add", "-A");
git($deep, "commit", "-qm", "deep");

# the submodule: v1 is pinned, then a v2 commit the dist doesn't pin
my $part = $root->child('Part.git');
$part->mkpath;
$part->child('Part.pm')->spew(qq{package Caravan::Test::Gsm::Part;\nour \$VERSION = "1";\n1;\n});
git($part, "init", "-q");
git($part, "add", "-A");
git($part, "commit", "-qm", "one");
git($part, "submodule", "--quiet", "add", "file://$deep", "Part");
git($part, "commit", "-qm", "deep");

# the dist: lib/Caravan/Test/Gsm is the submodule
my $repo = $root->child('Gsm-Dist.git');
$repo->child('lib/Caravan/Test')->mkpath;
$repo->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Gsm", VERSION_FROM => "lib/Caravan/Test/Gsm.pm");\n});
$repo->child('lib/Caravan/Test/Gsm.pm')->spew(qq{package Caravan::Test::Gsm;\nour \$VERSION = "1";\n1;\n});
git($repo, "init", "-q");
git($repo, "add", "-A");
git($repo, "commit", "-qm", "one");
git($repo, "submodule", "--quiet", "add", "file://$part", "lib/Caravan/Test/Gsm");
git($repo, "commit", "-qm", "submodule");
git($repo, "tag", "v1");

$part->child('Part.pm')->spew(qq{package Caravan::Test::Gsm::Part;\nour \$VERSION = "2";\n1;\n});
git($part, "commit", "-qam", "two");

my $probe = 'print join ",", $Caravan::Test::Gsm::Part::VERSION, $Caravan::Test::Gsm::Part::Deep::VERSION';

subtest 'main CLI, cpanfile git => with a ref' => sub {
    $app->write_cpanfile(<<"EOF");
requires 'Caravan::Test::Gsm', git => 'file://$repo', ref => 'v1';
EOF
    $app->run_ok("install");
    $app->run_ok("exec", "perl", "-MCaravan::Test::Gsm::Part", "-MCaravan::Test::Gsm::Part::Deep", "-e", $probe);
    is $app->stdout, "1,1", "the submodule at the pinned commit, and its own submodule";
};

subtest 'caravan cpanm, a git URL target' => sub {
    my $caravan = Caravan::Test::caravan_bin();
    my $home = Caravan::Test::tempdir();
    local $ENV{CARAVAN_HOME} = "$home/caravan";
    local $ENV{PERL_CPANM_HOME} = "$home/cpanm";
    my $out = `$caravan cpanm -n -L $home/l file://$repo 2>&1`;
    is $?, 0, "installs" or diag $out;
    ok -e "$home/l/lib/perl5/Caravan/Test/Gsm/Part.pm", "the submodule's module";
    ok -e "$home/l/lib/perl5/Caravan/Test/Gsm/Part/Deep.pm", "and its submodule's";
};

done_testing;
