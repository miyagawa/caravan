# caravan cpm / caravan cpanm: a cpanfile that takes two packages of one dist from the same git
# repository installs it, with no failed clone: the two requirements don't clone into
# one directory at once
use strict;
use Test::More;
use Caravan::Test;
use Path::Tiny;

plan skip_all => "no git" unless `git --version` =~ /git/;

my $caravan = Caravan::Test::caravan_bin();
my $home = path(Caravan::Test::tempdir());
delete local $ENV{PERL_CPANM_OPT};
delete local $ENV{PERL_CPM_OPT};

my $repo = $home->child('Caravan-Test-Two.git');
my %files = (
    'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Two", VERSION => "1");\n},
    'lib/Caravan/Test/Two.pm' => qq{package Caravan::Test::Two;\nour \$VERSION = "1";\n1;\n},
    'lib/Caravan/Test/Two/Extra.pm' => qq{package Caravan::Test::Two::Extra;\nour \$VERSION = "1";\n1;\n},
);
for (keys %files) { $repo->child($_)->parent->mkpath; $repo->child($_)->spew($files{$_}) }
my @git = ("git", "-C", "$repo", "-c", "user.name=t", "-c", "user.email=t\@t");
system(@git, "init", "-q") == 0 && system(@git, "add", "-A") == 0 && system(@git, "commit", "-qm", "one") == 0 or die;

my $cpanfile = "requires 'Caravan::Test::Two', git => 'file://$repo';\nrequires 'Caravan::Test::Two::Extra', git => 'file://$repo';\n";

# a few times each: the two clones race
for my $n (1 .. 3) {
    my $app = $home->child("cpm$n");
    $app->mkpath;
    $app->child('cpanfile')->spew($cpanfile);
    local $ENV{CARAVAN_HOME} = "$home/caravan-cpm$n";
    local $ENV{PERL_CPANM_HOME} = "$home/cpanm-cpm$n";
    my $out = `cd $app && $caravan cpm install 2>&1`;
    is $?, 0, "caravan cpm install ($n)" or diag $out;
    unlike $out, qr/^FAIL /m, "nothing failed ($n)";
    ok -f $app->child('local/lib/perl5/Caravan/Test/Two/Extra.pm'), "installed ($n)";
}

for my $n (1 .. 3) {
    my $app = $home->child("cpanm$n");
    $app->mkpath;
    $app->child('cpanfile')->spew($cpanfile);
    local $ENV{CARAVAN_HOME} = "$home/caravan-cpanm$n";
    local $ENV{PERL_CPANM_HOME} = "$home/cpanm-cpanm$n";
    my $out = `cd $app && $caravan cpanm -n -L $app/local --installdeps . 2>&1`;
    is $?, 0, "caravan cpanm --installdeps ($n)" or diag $out;
    unlike $out, qr/Failed cloning git repository/, "no failed clone ($n)";
    ok -f $app->child('local/lib/perl5/Caravan/Test/Two/Extra.pm'), "installed ($n)";
}

done_testing;
