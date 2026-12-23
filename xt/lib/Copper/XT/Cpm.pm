package Copper::XT::Cpm;
# Port of cpm's xt/lib/CLI.pm: cpm_install, with_same_local, with_same_home.
# Runs `copper cpm install ...` or the real cpm depending on COPPER_XT_IMPL.
#
# Logs don't have to match cpm's, so tests use the helpers below to ask what happened
# instead of matching cpm's "Dist-1.0| Successfully installed distribution" lines:
#   $r->installed          list of distvnames installed by that run
#   $r->installed_like(qr) the first installed distvname matching qr (or undef)
use v5.24;
use warnings;
use experimental qw(signatures);

use Capture::Tiny 'capture';
use Exporter 'import';
use File::Temp 'tempdir';
use Copper::XT;

our @EXPORT = qw(cpm_install with_same_local with_same_home);

my $TEMPDIR = tempdir CLEANUP => !$ENV{NO_CLEANUP};

package Copper::XT::Cpm::Result {
    no strict 'refs';
    sub new ($class, %argv) { bless \%argv, $class }
    for my $attr (qw(local out err exit home logfile)) {
        *$attr = sub ($self) { $self->{$attr} };
    }
    sub log ($self) {
        return $self->{_log} if defined $self->{_log};
        open my $fh, "<", $self->logfile or return $self->{_log} = '';
        $self->{_log} = do { local $/; <$fh> };
    }
    sub installed ($self) {
        my $log = $self->log;
        if (Copper::XT::is_copper()) {
            # store builds log "Built Dist-1.0"; reused ones "Using prebuilt Dist-1.0"
            return $log =~ /^(?:Successfully (?:re)?installed|Built|Using prebuilt) ([A-Za-z]\S*-v?\d[^\s|]*)$/mg;
        }
        return $log =~ /^\d+ \d+ +(?:DONE|INFO)? *install +\(?\S*\)? *(\S+)\|? *Successfully installed distribution/mg,
               $log =~ /(\S+)\| Successfully installed distribution/mg;
    }
    sub installed_like ($self, $re) {
        (grep { $_ =~ $re } $self->installed)[0];
    }
}

our ($_LOCAL, $_HOME);

sub with_same_local :prototype(&) ($sub) {
    local $_LOCAL = tempdir DIR => $TEMPDIR;
    $sub->();
}

sub with_same_home :prototype(&) ($sub) {
    local $_HOME = tempdir DIR => $TEMPDIR;
    $sub->();
}

sub cpm_install (@argv) {
    my $local = $_LOCAL || tempdir DIR => $TEMPDIR;
    my $home  = $_HOME  || tempdir DIR => $TEMPDIR;
    my @cmd = Copper::XT::tool_cmd('cpm');
    my ($out, $err, $exit) = capture {
        local %ENV = %ENV;
        delete $ENV{$_} for grep /^PERL_CPM_/, keys %ENV;
        $ENV{PERL5LIB} = Copper::XT::clean_perl5lib();
        $ENV{COPPER_HOME} = $home;
        $ENV{COPPER_CACHE_DIR} ||= Copper::XT::state_dir("cache");
        system @cmd, "install", "-L", $local, "--home", $home, @argv;
    };
    my $logfile = "$home/build.log";
    Copper::XT::Cpm::Result->new(home => $home, local => $local, out => $out, err => $err, exit => $exit, logfile => $logfile);
}

1;
